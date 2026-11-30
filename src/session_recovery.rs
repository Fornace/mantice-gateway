//! Session-local cache continuity after a fully successful completion.
use crate::inference::provider_config;
use crate::*;
mod identity;
mod store;
pub(crate) mod terminal;
#[cfg(test)]
mod tests;
pub(crate) use identity::configuration;
use identity::destination;
pub(crate) use store::initialize;

pub(crate) struct Recovery {
    scope: Option<session_scope::SessionScope>,
    observed: Option<store::Preference>,
    completed: bool,
}

impl Recovery {
    pub(crate) fn new(
        state: &AppState,
        scope: Option<session_scope::SessionScope>,
    ) -> Result<Self, String> {
        let observed = scope
            .as_ref()
            .map(|scope| store::load(&state.db, scope.as_str(), unix_seconds()))
            .transpose()?
            .flatten();
        Ok(Self {
            scope,
            observed,
            completed: false,
        })
    }

    pub(crate) fn reorder(&self, candidates: &mut [Candidate], model: &str) {
        let Some(preference) = self.observed.as_ref() else {
            return;
        };
        if let Some(index) = candidates.iter().position(|candidate| {
            destination(candidate, model) == preference.destination
                && configuration(
                    &provider_config(candidate),
                    &candidate.deployment.config,
                    &effective_upstream_model(&candidate.deployment.config, model),
                ) == preference.registry
        }) {
            // Priorities place new sessions. An existing warm destination leads
            // only while it remains in the current eligible candidate plan.
            candidates[..=index].rotate_right(1);
        }
    }

    pub(crate) fn observe(&mut self, outcome: &inference_stream::Outcome) {
        // Evidence is attempt-local: an earlier failure cannot poison a later
        // complete success, and a failed attempt never renews a binding.
        self.completed = outcome.completed
            && outcome.upstream_failed.is_none()
            && outcome.signature_error.is_none()
            && outcome
                .response
                .as_ref()
                .is_ok_and(|response| (200..300).contains(&response.status));
    }

    pub(crate) fn finish(
        &self,
        state: &AppState,
        candidate: &Candidate,
        model: &str,
        response: HttpResponse,
        committed: bool,
    ) -> HttpResponse {
        self.remember(state, candidate, model, &response, committed);
        response
    }

    fn remember(
        &self,
        state: &AppState,
        candidate: &Candidate,
        model: &str,
        response: &HttpResponse,
        committed: bool,
    ) {
        let Some(scope) = self.scope.as_ref() else {
            return;
        };
        let successful = ((200..300).contains(&response.status)
            && terminal::response_successful(response))
            || (response.status == 0 && committed);
        if !self.completed || !successful {
            return;
        }
        let routing = state.routing.read().expect("routing lock");
        if !candidate_enabled(&routing, candidate, model) {
            return; // A replaced or disabled destination cannot learn on completion.
        }
        let config = configuration(
            &provider_config(candidate),
            &candidate.deployment.config,
            &effective_upstream_model(&candidate.deployment.config, model),
        );
        // Completion renews an idle window, using the existing CAS to reject
        // stale concurrent writes. Persistence cannot undo delivered output.
        if let Err(error) = store::save(
            &state.db,
            scope.as_str(),
            self.observed.as_ref(),
            &config,
            &destination(candidate, model),
            unix_seconds(),
        ) {
            eprintln!("session preference persistence failed: {error}");
        }
    }
}
