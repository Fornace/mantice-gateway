//! Durable provider-native batch jobs sharing the gateway worker and ledger.
use super::*;
mod anthropic;
mod bedrock;
mod bindings;
mod client;
mod deferred;
mod dispatch;
mod gemini;
mod gemini_embeddings;
mod openai;
pub(super) use deferred::{Deferred, submit as submit_deferred};
pub(super) use dispatch::{dispatch, wait_until};
mod settle;
mod store;

pub(super) fn shape(endpoint: &str) -> BatchResult<ClientShape> {
    match endpoint {
        "/v1/chat/completions" => Ok(ClientShape::OpenAiChat),
        "/v1/responses" => Ok(ClientShape::OpenAiResponses),
        "/v1/embeddings" => Ok(ClientShape::Embeddings),
        _ => Err(invalid("native batch endpoint is unsupported")),
    }
}
pub(super) fn progress(state: &Arc<AppState>, lease: &str) -> BatchResult<()> {
    for mut job in store::pending(&state.db)? {
        if matches!(job.state.as_str(), "preparing" | "submitting") && job.upstream.is_empty() {
            // Known IDs poll after recovery. A missing ID is unresolved, never a fresh POST.
            store::fail(
                state,
                lease,
                &mut job,
                "unknown_submission",
                "worker exited during preparation/submission; saved inputs and original response retained; no replay",
            )?;
            continue;
        }
        if job
            .meta
            .get("poll_after")
            .and_then(Json::as_u64)
            .unwrap_or(0)
            > unix_seconds()
        {
            continue;
        }
        if job.state == "output_ready" {
            settle::downloaded(state, lease, &mut job)?;
            finalize::settle(&state.db, lease, &job.batch, required(&job.meta, "owner")?)?;
            continue;
        }
        let provider = state
            .providers
            .read()
            .expect("providers lock")
            .iter()
            .find(|provider| {
                provider.config.read().expect("provider config lock").id == job.provider
            })
            .cloned()
            .ok_or_else(|| {
                BatchError::from(format!(
                    "native provider {} missing; job {} retained",
                    job.provider, job.upstream
                ))
            })?;
        let config = provider
            .config
            .read()
            .expect("provider config lock")
            .clone();
        match job.meta.get("provider_kind").and_then(Json::as_str) {
            Some("anthropic") => anthropic::progress(state, lease, &mut job, &config)?,
            Some("openai") => openai::progress(state, lease, &mut job, &config)?,
            Some("bedrock") => bedrock::progress(state, lease, &mut job, &config)?,
            Some("gemini") => {
                gemini_progress(state, lease, &mut job, &config)?;
            }
            other => return Err(format!("native provider protocol {other:?} is unknown").into()),
        }
        finalize::settle(&state.db, lease, &job.batch, required(&job.meta, "owner")?)?;
    }
    Ok(())
}
fn gemini_progress(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    config: &ProviderConfig,
) -> BatchResult<()> {
    let client = client::Client::new(config)?;
    let response = client.poll(&job.upstream)?;
    store::raw(state, job, "poll", &response)?;
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(30)),
    )?;
    store::save(&state.db, lease, job)?;
    client::check(&response)?;
    let value = Json::parse(&response.body)?;
    let status = value
        .get("metadata")
        .and_then(|m| m.get("state"))
        .and_then(Json::as_str)
        .unwrap_or("");
    let done = value.get("done").and_then(Json::as_bool) == Some(true)
        || matches!(
            status,
            "JOB_STATE_SUCCEEDED"
                | "JOB_STATE_FAILED"
                | "JOB_STATE_CANCELLED"
                | "JOB_STATE_EXPIRED"
                | "BATCH_STATE_SUCCEEDED"
                | "BATCH_STATE_FAILED"
                | "BATCH_STATE_CANCELLED"
                | "BATCH_STATE_EXPIRED"
        );
    if !done {
        if store::stopping(&state.db, job)? && job.state != "cancelling" {
            job.state = "cancelling".into();
            store::save(&state.db, lease, job)?;
            let response = client.cancel(&job.upstream)?;
            store::raw(state, job, "cancel", &response)?;
            store::save(&state.db, lease, job)?;
            client::check(&response)?;
        }
        return Ok(());
    }
    job.set("operation", value.clone())?;
    let output = value
        .get("response")
        .or_else(|| value.get("metadata").and_then(|m| m.get("output")));
    if let Some(file) = output
        .and_then(|o| o.get("responsesFile"))
        .and_then(Json::as_str)
    {
        let response = client.download(file)?;
        store::raw(state, job, "output", &response)?;
        store::save(&state.db, lease, job)?;
        client::check(&response)?;
        job.state = "output_ready".into();
        store::save(&state.db, lease, job)?;
        settle::downloaded(state, lease, job)?;
    } else if let Some(rows) = output
        .and_then(|o| o.get("inlinedResponses"))
        .and_then(|o| o.get("inlinedResponses"))
        .and_then(Json::as_array)
    {
        settle::rows(state, lease, job, rows)?;
    } else {
        store::fail(state, lease, job, "native_batch_failed", &value.encode())?;
    }
    Ok(())
}
