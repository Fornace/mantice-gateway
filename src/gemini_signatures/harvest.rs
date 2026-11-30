//! Associate tool IDs and signatures across independently delivered SSE deltas.
use super::*;

#[derive(Default)]
struct Call {
    id: Option<String>,
    signature: Option<String>,
    /// A fragment addressed this slot with an id we could not read, or with a
    /// second, different id. The slot stays unattributable and is skipped when
    /// persisting, rather than withholding an otherwise complete answer.
    ambiguous: bool,
}

pub(crate) struct Collector {
    frames: sse::Frames,
    calls: BTreeMap<(u64, u64), Call>,
    /// The slot each choice last addressed, for argument-only continuations
    /// that carry neither an index nor an id.
    latest: BTreeMap<u64, u64>,
    gemini: bool,
    dirty: bool,
}

impl Collector {
    pub(crate) fn new(gemini: bool) -> Self {
        Self {
            frames: sse::Frames::new(),
            calls: BTreeMap::new(),
            latest: BTreeMap::new(),
            gemini,
            dirty: false,
        }
    }

    pub(crate) fn push(
        &mut self,
        bytes: &[u8],
        db: &Database,
        scope: Option<&str>,
    ) -> Result<(), String> {
        for frame in self.frames.push(bytes) {
            // A frame this collector cannot read is a frame it cannot harvest
            // from, and nothing more. Whether undecodable bytes or a `data:`
            // line that is not JSON make the completion invalid belongs to the
            // response validator; deciding it here would withhold an answer the
            // provider already produced over a frame we only wanted to observe.
            let Ok(block) = std::str::from_utf8(&frame) else {
                eprintln!("signature stream frame was not UTF-8; not harvested");
                continue;
            };
            let Some(payload) = sse::payload(block) else {
                continue;
            };
            if payload == "[DONE]" {
                self.persist(db, scope)?;
                continue;
            }
            let Ok(json) = Json::parse(payload.as_bytes()) else {
                continue;
            };
            self.json(&json);
            let finished = json
                .get("choices")
                .and_then(Json::as_array)
                .is_some_and(|choices| {
                    choices
                        .iter()
                        .any(|c| c.get("finish_reason").is_some_and(|v| v != &Json::Null))
                })
                || json.get("type").and_then(Json::as_str) == Some("response.completed");
            if finished {
                self.persist(db, scope)?;
            }
        }
        Ok(())
    }

    pub(crate) fn json(&mut self, body: &Json) {
        for (position, choice) in body
            .get("choices")
            .and_then(Json::as_array)
            .unwrap_or(&[])
            .iter()
            .enumerate()
        {
            let choice_index = choice
                .get("index")
                .and_then(Json::as_u64)
                .unwrap_or(position as u64);
            for key in ["message", "delta"] {
                let Some(carrier) = choice.get(key) else {
                    continue;
                };
                for call in carrier
                    .get("tool_calls")
                    .and_then(Json::as_array)
                    .unwrap_or(&[])
                {
                    self.call(choice_index, call.get("index").and_then(Json::as_u64), call);
                }
                if self.gemini
                    && let Some(sig) = carrier
                        .get("reasoning_details")
                        .and_then(Json::as_array)
                        .and_then(|details| {
                            details.iter().find_map(|d| {
                                (d.get("type").and_then(Json::as_str)
                                    == Some("reasoning.encrypted")
                                    && d.get("format").and_then(Json::as_str)
                                        == Some("google-gemini-v1"))
                                .then(|| d.get("data").and_then(Json::as_str))
                                .flatten()
                                .filter(|s| !s.is_empty())
                            })
                        })
                    && let Some(call) = self.calls.get_mut(&(choice_index, 0))
                    && call.signature.is_none()
                {
                    call.signature = Some(sig.to_string());
                    self.dirty = true;
                }
            }
        }
        // Native Responses ownership also traverses this collector. Function-call
        // item IDs are not call IDs; preserve call_id exactly as the client sees it.
        if body.get("type").and_then(Json::as_str) == Some("response.output_item.done") {
            if let Some(item) = body.get("item") {
                self.response_item(
                    body.get("output_index").and_then(Json::as_u64).unwrap_or(0),
                    item,
                );
            }
        } else if body.get("object").and_then(Json::as_str) == Some("response") {
            for (index, item) in body
                .get("output")
                .and_then(Json::as_array)
                .unwrap_or(&[])
                .iter()
                .enumerate()
            {
                self.response_item(index as u64, item);
            }
        }
    }

    fn response_item(&mut self, index: u64, item: &Json) {
        if item.get("type").and_then(Json::as_str) != Some("function_call") {
            return;
        }
        // An item we cannot address records nothing, exactly as an unattributable
        // streamed slot does. The completion it arrived with is still whole.
        let Some(id) = item.get("call_id").and_then(Json::as_str) else {
            eprintln!("Responses function call has no call_id; its signature slot is skipped");
            return;
        };
        self.call(0, Some(index), &object([("id", Json::string(id))]));
    }

    /// Providers disagree on how a streamed tool call is addressed. OpenAI-shaped
    /// deltas carry an explicit `index` on every fragment; others — including our
    /// own Gemini normalisation, which mints an id per frame — emit one call per
    /// frame with an id and no index at all. Falling back to the position inside
    /// the current frame collapses those onto slot 0, so a second call arrives
    /// looking like the first call changing its id. Address by explicit index
    /// first, then by id, and only then by the slot this choice last used.
    fn slot(&self, choice: u64, explicit: Option<u64>, id: Option<&str>) -> u64 {
        if let Some(index) = explicit {
            return index;
        }
        let Some(id) = id else {
            return self.latest.get(&choice).copied().unwrap_or(0);
        };
        let mut slots = self.calls.range((choice, 0)..=(choice, u64::MAX));
        if let Some(((_, slot), _)) = slots.find(|(_, call)| call.id.as_deref() == Some(id)) {
            return *slot;
        }
        self.calls
            .range((choice, 0)..=(choice, u64::MAX))
            .map(|((_, slot), _)| *slot + 1)
            .max()
            .unwrap_or(0)
    }

    fn call(&mut self, choice: u64, explicit: Option<u64>, value: &Json) {
        let raw = value.get("id").filter(|id| *id != &Json::Null);
        // An id of another type is unreadable rather than fatal, and an empty
        // id is an ordinary continuation fragment: neither is worth failing a
        // completion the provider already produced and charged for.
        let unreadable = raw.is_some_and(|id| id.as_str().is_none());
        let id = raw.and_then(Json::as_str).filter(|id| !id.is_empty());
        let slot = self.slot(choice, explicit, id);
        let call = self.calls.entry((choice, slot)).or_default();
        call.ambiguous |= unreadable;
        match (id, call.id.as_deref()) {
            (Some(id), Some(old)) if old != id => call.ambiguous = true,
            (Some(id), _) => call.id = Some(id.into()),
            (None, _) => {}
        }
        if let Some(signature) = readable_signature(value) {
            // Two different signatures on one slot leave no way to tell which
            // call each belongs to, and a signature bound to the wrong call is
            // the one outcome worse than no row at all. Make the slot
            // unattributable — it is skipped, the completion still ships.
            if call
                .signature
                .as_deref()
                .is_some_and(|old| old != signature)
            {
                call.ambiguous = true;
            } else {
                call.signature = Some(signature.into());
            }
        }
        self.latest.insert(choice, slot);
        self.dirty = true;
    }

    pub(crate) fn persist(
        &mut self,
        database: &Database,
        scope: Option<&str>,
    ) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        let mut entries = BTreeMap::new();
        let mut choices = BTreeSet::new();
        for ((choice, _), call) in &self.calls {
            let first = choices.insert(*choice);
            // An unattributable fragment costs at most a handoff marker, and a
            // missing row is never evidence of provenance either way. Skip it
            // instead of withholding a completion that is otherwise whole.
            let Some(id) = call.id.as_deref().filter(|_| !call.ambiguous) else {
                continue;
            };
            let signature = match call.signature.as_deref() {
                Some(signature) => Some(signature),
                None if first && !self.gemini => Some(HANDOFF),
                // Gemini closed a first call without signing it. The answer is
                // already produced and paid for, so record nothing and let the
                // next turn read the absence for what it is. Never write the
                // handoff marker here: that would assert a provenance this call
                // does not have.
                None if first => {
                    eprintln!("Gemini first tool call {id} arrived unsigned; nothing persisted");
                    None
                }
                None => None,
            };
            if let Some(signature) = signature
                && entries
                    .insert(id.to_string(), signature.to_string())
                    .is_some_and(|old| old != signature)
            {
                // One id, two signatures: persisting either would bind a real
                // signature to a call that may not have produced it. Drop the
                // id entirely and let replay fall back to the transfer marker.
                entries.remove(id);
                eprintln!("tool-call id {id} carried conflicting signatures; nothing persisted");
            }
        }
        storage::remember(database, scope, &entries)?;
        self.dirty = false;
        Ok(())
    }
}
