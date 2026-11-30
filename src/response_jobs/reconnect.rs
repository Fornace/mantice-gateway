use super::*;

pub(crate) fn request(
    state: &AppState,
    prepared: &PreparedRequest,
    config: &ProviderConfig,
    context: &Context,
    streaming: bool,
    sink: &mut Option<ClientStreamSink<'_>>,
) -> inference_stream::Outcome {
    let started = Instant::now();
    let mut adapter =
        provider_adapters::StreamAdapter::new(provider_adapters::for_prepared(prepared));
    let mut outcome = transport::request_once(
        state,
        prepared,
        config,
        context,
        streaming,
        sink,
        &mut adapter,
    );
    let mut committed = outcome.committed;
    // A buffered internal caller cannot safely concatenate interrupted streams
    // without owning delivery acknowledgements. Real client streams can resume.
    for _ in 0..2 {
        if !streaming || sink.is_none() || !retryable(&outcome) || context.terminal() {
            break;
        }
        let Some(cursor) = context.resume_cursor() else {
            break;
        };
        let Some(reference) = context.reference() else {
            break;
        };
        // An exhausted finite budget stops resumption; an unlimited provider
        // resumes under its own zero (unlimited) GET timeout.
        let remaining = timeout_policy::remaining(config.timeout_ms, started.elapsed());
        if remaining.is_some_and(|left| left.as_millis() == 0) {
            break;
        }
        let Ok(mut target) = target::resolve(state, &reference.binding) else {
            break;
        };
        if let Some(left) = remaining {
            target.config.timeout_ms = left.as_millis().min(u64::MAX as u128) as u64;
        }
        let target = target.resource(
            &reference.binding.upstream_id,
            false,
            &format!("stream=true&starting_after={cursor}"),
        );
        // Never call POST again, even if retrieving the original job fails.
        outcome = transport::request_once(
            state,
            &target.prepared,
            &target.config,
            context,
            true,
            sink,
            &mut adapter,
        );
        committed |= outcome.committed;
    }
    if streaming && sink.is_some() && context.snapshot_mode() && !context.terminal() {
        snapshot_follow::run(
            state,
            config,
            context,
            started,
            sink,
            &mut adapter,
            &mut outcome,
        );
        committed |= outcome.committed;
    }
    outcome.committed = committed;
    outcome.started = committed;
    if matches!(
        outcome.response,
        Err(upstream_http::Error::DeploymentInterrupted { .. })
    ) {
        return outcome;
    }
    if committed
        && !context.terminal()
        && !matches!(outcome.response, Err(upstream_http::Error::ClientWrite))
    {
        let error = match &outcome.response {
            Ok(response) if is_content_moderation_refusal(&response.body) => {
                content_policy_violation_error(&response.body)
            }
            _ => submission::uncertain(
                context,
                "background stream interrupted; retrieve the existing response",
            ),
        };
        let payload = Json::parse(&error.body).expect("owned error JSON");
        let terminal = format!(
            "event: error\ndata: {}\n\n",
            object([
                ("type", Json::string("error")),
                ("error", payload.get("error").cloned().unwrap_or(Json::Null)),
            ])
            .encode()
        );
        if sink
            .as_mut()
            .is_some_and(|sink| !sink(200, "text/event-stream", terminal.as_bytes()))
        {
            outcome.response = Err(upstream_http::Error::ClientWrite);
        }
    }
    outcome
}

fn retryable(outcome: &inference_stream::Outcome) -> bool {
    match &outcome.response {
        Ok(response) if is_content_moderation_refusal(&response.body) => false,
        Ok(response) => {
            response.retry_after.is_none()
                && ((200..300).contains(&response.status) && outcome.upstream_failed.is_some()
                    || response.status >= 500)
        }
        Err(upstream_http::Error::Transport { .. }) => true,
        _ => false,
    }
}
