use super::*;

#[derive(Clone)]
pub(crate) struct Reference {
    pub binding: Binding,
    pub locator: String,
}

#[derive(Default)]
struct Progress {
    reference: Option<Reference>,
    submission_handle: Option<String>,
    cursor: Option<u64>,
    complete_cursor: bool,
    terminal: bool,
    created_event: bool,
    snapshot_mode: bool,
}

pub(crate) struct Context {
    key: LocatorKey,
    owner: ApiPrincipal,
    binding: Binding,
    progress: Mutex<Progress>,
    submission: Option<submission_state::Guard>,
}

impl Context {
    pub(crate) fn for_submission(
        state: &AppState,
        principal: &ApiPrincipal,
        candidate: &Candidate,
        prepared: &PreparedRequest,
        model: &str,
        original: &Json,
    ) -> Result<Self, PreparationError> {
        if matches!(principal, ApiPrincipal::Anonymous) {
            return Err("background Responses jobs require an authenticated owner".into());
        }
        if candidate.delivery != DeliveryStrategy::Native {
            return Err("background Responses jobs require native delivery".into());
        }
        let target = target::for_candidate(candidate, model)?;
        let fingerprint = target::fingerprint(prepared);
        if !constant_time_eq(&fingerprint, &target::fingerprint(&target.prepared)) {
            return Err("Responses job transport cannot be reconstructed safely".into());
        }
        let wire = Json::parse(&prepared.body)?;
        if wire.get("background").and_then(Json::as_bool) != Some(true) {
            return Err("Responses background mode was not preserved by this route".into());
        }
        for field in ["background", "store", "stream", "previous_response_id"] {
            if wire.get(field) != original.get(field) {
                return Err(
                    format!("Responses job option {field} was changed by this route").into(),
                );
            }
        }
        let key = LocatorKey::load(&state.db).map_err(|_| PreparationError::Storage)?;
        if !resource_index::refresh(&state.db, &key, None).map_err(|_| PreparationError::Storage)? {
            return Err(PreparationError::Storage);
        }
        let job_id = ledger::reserve(state, principal, candidate, original)?;
        Ok(Self {
            key,
            submission: Some(submission_state::Guard::new(&state.db, &job_id)),
            owner: principal.clone(),
            binding: Binding {
                job_id,
                provider_id: target.config.id,
                deployment_id: candidate.deployment.config.id.clone(),
                upstream_model: model.to_string(),
                upstream_id: String::new(),
                transport_fingerprint: fingerprint,
                created_streaming: wire.get("stream").and_then(Json::as_bool).unwrap_or(false),
            },
            progress: Mutex::new(Progress {
                complete_cursor: true,
                ..Progress::default()
            }),
        })
    }

    pub(super) fn for_retrieval(
        key: LocatorKey,
        principal: &ApiPrincipal,
        reference: Reference,
        cursor: Option<u64>,
    ) -> Self {
        Self {
            key,
            submission: None,
            owner: principal.clone(),
            binding: reference.binding.clone(),
            progress: Mutex::new(Progress {
                reference: Some(reference),
                submission_handle: None,
                cursor,
                complete_cursor: true,
                terminal: false,
                created_event: cursor.is_some(),
                snapshot_mode: false,
            }),
        }
    }

    pub(crate) fn begin_submission(&self) -> Result<(), HttpResponse> {
        match &self.submission {
            Some(guard) => guard.begin(),
            None => Err(HttpResponse::error(409, "not a Responses creation context")),
        }
    }

    pub(crate) fn finish_submission(&self, outcome: &inference_stream::Outcome) {
        if let Some(guard) = &self.submission {
            guard.finish(outcome);
        }
    }

    pub(crate) fn reference(&self) -> Option<Reference> {
        self.progress
            .lock()
            .expect("response progress lock")
            .reference
            .clone()
    }

    pub(super) fn submission_handle(&self) -> Option<String> {
        self.progress
            .lock()
            .expect("response progress lock")
            .submission_handle
            .clone()
    }

    pub(super) fn halt_recovery(&self, state: &AppState) -> Result<(), String> {
        let reference = self.reference();
        let job_id = reference
            .as_ref()
            .map_or(&self.binding.job_id, |r| &r.binding.job_id);
        poll_queue::halt(&state.db, job_id, "policy_refusal")
    }

    /// Applies only to the primary resource ID. Tool/item IDs remain untouched.
    /// Retrieval reuses the original locator even for an administrator, so
    /// polling cannot silently transfer ownership to a different principal.
    pub(crate) fn map_response(&self, state: &AppState, response: &mut Json) -> Result<(), String> {
        let raw = response.clone();
        let fields = match response {
            Json::Object(fields) => fields,
            _ => return Err("upstream Responses resource is not an object".to_string()),
        };
        if fields.get("object").and_then(Json::as_str) != Some("response") {
            return Err("upstream Responses resource has an invalid object type".into());
        }
        let id = fields
            .get("id")
            .and_then(Json::as_str)
            .ok_or_else(|| "upstream Responses resource has no ID".to_string())?;
        let mut progress = self.progress.lock().expect("response progress lock");
        if let Some(reference) = &progress.reference {
            if id != reference.binding.upstream_id {
                return Err("upstream changed the accepted Responses resource ID".to_string());
            }
        } else {
            let mut binding = self.binding.clone();
            binding.upstream_id = id.to_string();
            let locator = self.key.encode(&binding, &self.owner)?;
            let reference = Reference { binding, locator };
            observation::capture(&state.db, &reference)?;
            progress.submission_handle = Some(self.key.submission_handle(&reference));
            let reference = acceptance::resolve(&state.db, reference, &self.key)?;
            // A failed commit must not publish an unowned reference that a
            // subsequent stream/reconnect can mistake for accepted state.
            progress.reference = Some(reference);
        }
        let reference = progress
            .reference
            .as_ref()
            .expect("accepted response reference");
        if accounting::observe(state, reference, &raw).is_err() {
            // Acceptance and its recovery queue were committed independently.
            // Billing must not hide a real result from its authenticated owner;
            // the worker retries settlement without another generation.
            eprintln!("Responses billing remains unsettled; original resource delivery preserved");
        }
        fields.insert(
            "id".to_string(),
            Json::string(
                &progress
                    .reference
                    .as_ref()
                    .expect("accepted response reference")
                    .locator,
            ),
        );
        Ok(())
    }

    /// A replayed sequence is skipped; a missing sequence disables automatic
    /// reconnect rather than risking duplicate output on a later connection.
    pub(super) fn should_deliver(&self, event: &Json) -> bool {
        let progress = self.progress.lock().expect("response progress lock");
        let Some(sequence) = event.get("sequence_number").and_then(Json::as_u64) else {
            return true;
        };
        !progress.cursor.is_some_and(|cursor| sequence <= cursor)
    }

    /// Advance only after the validated frame was written successfully. A failed
    /// write must not make reconnect skip an event the client never received.
    pub(super) fn delivered(&self, event: &Json) {
        let mut progress = self.progress.lock().expect("response progress lock");
        progress.created_event |=
            event.get("type").and_then(Json::as_str) == Some("response.created");
        if let Some(sequence) = event.get("sequence_number").and_then(Json::as_u64) {
            progress.cursor = Some(sequence);
        } else {
            progress.complete_cursor = false;
        }
    }

    pub(super) fn snapshot_delivered(&self) {
        let mut progress = self.progress.lock().expect("response progress lock");
        progress.created_event = true;
        progress.snapshot_mode = true;
        progress.complete_cursor = false;
    }

    pub(super) fn created_event(&self) -> bool {
        self.progress
            .lock()
            .expect("response progress lock")
            .created_event
    }

    pub(super) fn snapshot_mode(&self) -> bool {
        self.progress
            .lock()
            .expect("response progress lock")
            .snapshot_mode
    }

    pub(super) fn resume_cursor(&self) -> Option<u64> {
        let progress = self.progress.lock().expect("response progress lock");
        if progress.complete_cursor
            && !progress.terminal
            && progress
                .reference
                .as_ref()
                .is_some_and(|reference| reference.binding.created_streaming)
        {
            progress.cursor
        } else {
            None
        }
    }

    /// Call only after a real terminal event/body has been handled, not merely
    /// because an early lifecycle event contains a resource with final status.
    pub(super) fn mark_terminal(&self) {
        self.progress
            .lock()
            .expect("response progress lock")
            .terminal = true;
    }

    pub(super) fn terminal(&self) -> bool {
        self.progress
            .lock()
            .expect("response progress lock")
            .terminal
    }
}
