//! Native work discovered during inline failover is coalesced before submission.
use super::*;

pub(in crate::batches::worker) struct Deferred {
    pub(in crate::batches::worker) owner: String,
    pub(in crate::batches::worker) id: String,
    pub(in crate::batches::worker) body: Json,
    pub(in crate::batches::worker) candidate: Candidate,
    pub(in crate::batches::worker) prepared: PreparedRequest,
}

#[allow(clippy::too_many_arguments)]
pub(in crate::batches::worker) fn submit(
    state: &AppState,
    lease: &str,
    batch: &str,
    endpoint: &str,
    expires_at: u64,
    work: Vec<Deferred>,
) -> BatchResult<()> {
    let mut groups = BTreeMap::<String, (String, Candidate, String, Vec<Json>)>::new();
    for work in work {
        let Deferred {
            owner,
            id,
            body,
            candidate,
            prepared,
        } = work;
        let model =
            effective_upstream_model(&candidate.deployment.config, required(&body, "model")?);
        let config = candidate
            .provider
            .config
            .read()
            .expect("provider config lock")
            .clone();
        let provider_endpoint = if prepared.url.ends_with("/chat/completions") {
            "/v1/chat/completions"
        } else if prepared.url.ends_with("/responses") {
            "/v1/responses"
        } else {
            endpoint
        };
        let reasoning = reasoning_receipt(
            Some(&body),
            &candidate.deployment.config.params,
            &candidate.deployment.config.provider_id,
            &model,
            &prepared,
            &candidate.deployment.config.id,
        );
        let key = format!(
            "{}/{model}/{provider_endpoint}",
            candidate.deployment.config.id
        );
        let line = object([
            ("id", Json::string(id)),
            ("body", body),
            ("wire", Json::parse(&prepared.body)?),
            ("provider_shape", Json::string(&prepared.provider_shape)),
            ("direct", Json::Bool(prepared.direct)),
            ("prepared_url", Json::string(&prepared.url)),
            (
                "legacy_completion_chat_adapter",
                Json::Bool(prepared.legacy_completion_chat_adapter),
            ),
            (
                "adapter_definition",
                bindings::adapter_definition(&config, &model),
            ),
            (
                "gemini_reasoning_adapter",
                Json::Bool(config.kind == "gemini" && prepared.provider_shape == "openai"),
            ),
            ("endpoint", Json::string(provider_endpoint)),
            ("reasoning", reasoning),
        ]);
        groups
            .entry(key)
            .or_insert_with(|| (owner, candidate, model, Vec::new()))
            .3
            .push(line);
    }
    for (_, (owner, candidate, model, lines)) in groups {
        dispatch::submit(
            state, lease, batch, &owner, endpoint, expires_at, candidate, model, lines,
        )?;
    }
    Ok(())
}
