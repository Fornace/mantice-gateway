//! Persist Gemini signatures before completion delivery and restore them on replay.
//! The handoff marker is recorded only for calls observed on non-Gemini routes.
//! A missing row is never evidence that a call came from another model.
use crate::*;
mod buffered;
mod harvest;
pub(crate) use buffered::harvest_response;
mod storage;
#[cfg(test)]
mod tests;
pub(crate) use harvest::Collector;
pub(crate) use storage::initialize;

const HANDOFF: &str = "skip_thought_signature_validator";
pub(crate) const ERROR_CODE: &str = "gemini_signature_continuity_unavailable";

pub(crate) fn is_gemini(config: &ProviderConfig, model: &str) -> bool {
    config.kind == "gemini" || model.to_ascii_lowercase().contains("gemini")
}

pub(crate) fn failure(error: &str) -> HttpResponse {
    eprintln!("Gemini signature continuity failed: {error}");
    let mut response = HttpResponse::json(
        503,
        object([(
            "error",
            object([
                ("type", Json::string("gateway_error")),
                ("code", Json::string(ERROR_CODE)),
                (
                    "message",
                    Json::string(
                        "Tool-call signature continuity is unavailable. Repair storage before retrying. History created before durable capture may require a new user turn.",
                    ),
                ),
                ("retryable", Json::Bool(true)),
            ]),
        )]),
    );
    response.headers.push(("Retry-After".into(), "5".into()));
    response
}

pub(crate) fn call_signature(call: &Json) -> Result<Option<&str>, String> {
    let nested = call
        .get("extra_content")
        .and_then(|extra| extra.get("google"))
        .and_then(|google| google.get("thought_signature"));
    let direct = call.get("thought_signature");
    fn parse(value: Option<&Json>) -> Result<Option<&str>, String> {
        value
            .map(|value| {
                value
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "invalid client-carried Gemini signature".into())
            })
            .transpose()
    }
    let nested = parse(nested)?;
    let direct = parse(direct)?;
    if nested.is_some() && direct.is_some() && nested != direct {
        return Err("conflicting client-carried Gemini signatures".into());
    }
    Ok(nested.or(direct))
}

/// A carried signature we cannot read is not a signature. Every reader below
/// has a stored row or Google's transfer marker to fall back on, so reading it
/// as absent costs continuity at worst, where refusing costs the caller a whole
/// completion over a field the gateway did not write.
fn readable_signature(call: &Json) -> Option<&str> {
    match call_signature(call) {
        Ok(signature) => signature,
        Err(error) => {
            eprintln!("Gemini signature unreadable, treated as absent: {error}");
            None
        }
    }
}

pub fn unique_call_id() -> String {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    format!(
        "call_{nanos:x}_{:x}_{:x}",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

/// Both keys name Google's own wire namespace, so a client that parked a scalar
/// there cannot have meant anything a provider would read. Replace it instead of
/// refusing: a malformed field the gateway did not write must not cost the turn.
fn carrier<'a>(
    fields: &'a mut BTreeMap<String, Json>,
    key: &str,
) -> &'a mut BTreeMap<String, Json> {
    let slot = fields
        .entry(key.into())
        .or_insert_with(|| object([] as [(&str, Json); 0]));
    if !matches!(slot, Json::Object(_)) {
        eprintln!("tool-call {key} was not an object; replaced to carry the Gemini signature");
        *slot = object([] as [(&str, Json); 0]);
    }
    let Json::Object(fields) = slot else {
        unreachable!("replaced above")
    };
    fields
}

pub fn set_signature(call: &mut Json, signature: &str) -> Result<(), String> {
    let Json::Object(fields) = call else {
        return Err("invalid tool call".into());
    };
    // Leave exactly one signature on the call. `call_signature` already prefers
    // the nested slot, so dropping the flat copy loses nothing — but leaving a
    // stale one behind makes the call read as self-contradicting to every later
    // reader, including the wire builder in `prepare::gemini_chat`.
    fields.remove("thought_signature");
    let google = carrier(carrier(fields, "extra_content"), "google");
    google.insert("thought_signature".into(), Json::string(signature));
    Ok(())
}

/// Restore available real signatures throughout history. Google requires the
/// first function call in each current-turn step, including parallel steps.
/// Handoff markers are restricted to those required calls with known provenance.
pub(crate) fn inject_openai(
    database: &Database,
    scope: Option<&str>,
    body: &mut Json,
) -> Result<usize, String> {
    let Some(Json::Array(messages)) = body.get_mut("messages") else {
        return Ok(0);
    };
    let start = messages
        .iter()
        .rposition(|m| m.get("role").and_then(Json::as_str) == Some("user"))
        .unwrap_or(0);
    let mut wanted = BTreeSet::new();
    for message in messages.iter() {
        if message.get("role").and_then(Json::as_str) != Some("assistant") {
            continue;
        }
        for call in message
            .get("tool_calls")
            .and_then(Json::as_array)
            .unwrap_or(&[])
        {
            // A call with no usable id has no row to look up. That is a lookup
            // we cannot perform, not a reason to refuse the conversation.
            if readable_signature(call).is_none()
                && let Some(id) = tool_call_id(call)
            {
                wanted.insert(id.to_string());
            }
        }
    }
    let stored = if wanted.is_empty() {
        BTreeMap::new()
    } else {
        storage::load(database, scope, &wanted)?
    };
    let (mut count, mut markers) = (0, 0);
    for (position, message) in messages.iter_mut().enumerate() {
        if message.get("role").and_then(Json::as_str) != Some("assistant") {
            continue;
        }
        // Legacy clients may carry Google's first-call signature in reasoning_details.
        // Only the explicitly Google encrypted record qualifies, never another model's reasoning.
        let replay = message
            .get("reasoning_details")
            .and_then(Json::as_array)
            .and_then(|details| {
                details.iter().find(|d| {
                    d.get("type").and_then(Json::as_str) == Some("reasoning.encrypted")
                        && d.get("format").and_then(Json::as_str) == Some("google-gemini-v1")
                })
            })
            .and_then(|d| d.get("data"))
            .and_then(Json::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let Some(Json::Array(calls)) = message.get_mut("tool_calls") else {
            continue;
        };
        for (index, call) in calls.iter_mut().enumerate() {
            if readable_signature(call).is_some() {
                continue;
            }
            drop_unreadable(call);
            let required = position >= start && index == 0;
            let signature = tool_call_id(call)
                .and_then(|id| stored.get(id))
                .map(String::as_str)
                .filter(|signature| *signature != HANDOFF)
                .or(if index == 0 { replay.as_deref() } else { None })
                // Google requires the first call of each current-turn step to
                // carry a signature, and history older than durable capture, or
                // than the 72h window, has none to carry. Google's own answer to
                // that is this marker, honoured by both Vertex and the Gemini
                // API at a stated reasoning cost. Refusing costs the turn
                // instead, and every turn after it, permanently.
                .or(required.then_some(HANDOFF));
            let Some(signature) = signature else { continue };
            markers += usize::from(signature == HANDOFF);
            match set_signature(call, signature) {
                Ok(()) => count += 1,
                Err(error) => eprintln!("Gemini signature not restored: {error}"),
            }
        }
    }
    if markers > 0 {
        eprintln!(
            "Gemini reasoning continuity degraded: {markers} required tool call(s) replayed on the transfer marker"
        );
    }
    Ok(count)
}

/// Leave nothing behind that a later reader would refuse. Having decided these
/// carriers say nothing, the request must not still contain them: the wire
/// builder in `prepare::gemini_chat` reads them strictly and would burn every
/// Gemini candidate over a field this gateway has already chosen to ignore.
fn drop_unreadable(call: &mut Json) {
    if call_signature(call).is_ok() {
        return;
    }
    let Json::Object(fields) = call else { return };
    fields.remove("thought_signature");
    if let Some(Json::Object(extra)) = fields.get_mut("extra_content")
        && let Some(Json::Object(google)) = extra.get_mut("google")
    {
        google.remove("thought_signature");
    }
}

fn tool_call_id(call: &Json) -> Option<&str> {
    call.get("id")
        .and_then(Json::as_str)
        .filter(|id| !id.is_empty())
}

/// Buffered client envelopes use the same collector as streamed client frames.
#[cfg(test)]
pub(crate) fn harvest_json(
    database: &Database,
    scope: Option<&str>,
    body: &Json,
    gemini: bool,
) -> Result<(), String> {
    let mut collector = Collector::new(gemini);
    collector.json(body);
    collector.persist(database, scope)
}
