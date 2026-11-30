use super::*;

/// A provider answered a real client stream with a buffered snapshot. Continue
/// its original GET, emitting snapshots only, inside the original HTTP
/// deadline; a zero provider timeout removes that deadline entirely.
pub(super) fn run(
    state: &AppState,
    config: &ProviderConfig,
    context: &Context,
    started: Instant,
    sink: &mut Option<ClientStreamSink<'_>>,
    adapter: &mut provider_adapters::StreamAdapter,
    outcome: &mut inference_stream::Outcome,
) {
    let Some(reference) = context.reference() else {
        return;
    };
    let deadline = timeout_policy::duration(config.timeout_ms);
    let mut failures = 0_u32;
    let mut heartbeat = Instant::now();
    while !context.terminal() && eligible(outcome) {
        let now = unix_seconds();
        let delay = match &outcome.response {
            Ok(response) => response
                .retry_after
                .as_deref()
                .and_then(|value| retry_after_timestamp(value, now.saturating_add(1)))
                .map(|at| at.saturating_sub(now)),
            _ => None,
        }
        .unwrap_or((2_u64 << failures.min(4)).min(30))
        .max(1);
        if stopped(state, &reference, now.saturating_add(delay), outcome) {
            break;
        }
        let wait_started = Instant::now();
        while wait_started.elapsed() < Duration::from_secs(delay) {
            if deployment_retirement::interrupted() {
                outcome.response = Err(upstream_http::Error::DeploymentInterrupted {
                    upstream_started: Some(true),
                });
                return;
            }
            if deadline.is_some_and(|limit| started.elapsed() >= limit) {
                return;
            }
            let Some(client) = sink.as_mut() else { return };
            if !client(0, "", &[])
                || (heartbeat.elapsed() >= Duration::from_secs(1)
                    && !client(
                        200,
                        "text/event-stream",
                        b": mantice response job pending\n\n",
                    ))
            {
                outcome.response = Err(upstream_http::Error::ClientWrite);
                return;
            }
            if heartbeat.elapsed() >= Duration::from_secs(1) {
                heartbeat = Instant::now();
            }
            thread::sleep(Duration::from_millis(100).min(
                deadline.map_or(Duration::from_millis(100), |limit| {
                    limit.saturating_sub(started.elapsed())
                }),
            ));
        }
        let remaining = deadline.map(|limit| limit.saturating_sub(started.elapsed()));
        if remaining.is_some_and(|left| left.as_millis() == 0) {
            break;
        }
        // FIN alone can mean a valid write-side half-close. A harmless SSE
        // write also detects receivers that closed after the last keepalive.
        if sink.as_mut().is_none_or(|client| {
            !client(
                200,
                "text/event-stream",
                b": mantice response job pending\n\n",
            )
        }) {
            outcome.response = Err(upstream_http::Error::ClientWrite);
            break;
        }
        // Recheck stops immediately before I/O, not just before a long wait.
        if stopped(state, &reference, now.saturating_add(delay), outcome) {
            break;
        }
        let Ok(mut target) = target::resolve(state, &reference.binding) else {
            break;
        };
        // Each snapshot GET stays a bounded observation even with no overall
        // deadline: one hung GET must not wedge the follow loop.
        target.config.timeout_ms =
            remaining.map_or(5_000, |left| left.as_millis().min(5_000) as u64);
        let target = target.resource(&reference.binding.upstream_id, false, "stream=false");
        *outcome = transport::request_once(
            state,
            &target.prepared,
            &target.config,
            context,
            false,
            &mut None,
            adapter,
        );
        outcome.committed = true;
        outcome.started = true;
        if let Ok(response) = &mut outcome.response
            && (200..300).contains(&response.status)
            && outcome.upstream_failed.is_none()
        {
            let snapshot = Json::parse(&response.body)
                .and_then(|resource| wire_format::snapshot_stream(resource, context));
            let (bytes, terminal) = match snapshot {
                Ok(value) => value,
                Err(error) => {
                    outcome.upstream_failed = Some(error);
                    break;
                }
            };
            if sink
                .as_mut()
                .is_none_or(|client| !client(200, "text/event-stream", &bytes))
            {
                outcome.response = Err(upstream_http::Error::ClientWrite);
                break;
            }
            response.body.clear();
            response.content_type = "text/event-stream".into();
            outcome.streaming = true;
            context.snapshot_delivered();
            if terminal {
                context.mark_terminal();
            }
            failures = 0;
        } else {
            failures = failures.saturating_add(1);
        }
    }
}

fn stopped(
    state: &AppState,
    reference: &context::Reference,
    until: u64,
    outcome: &mut inference_stream::Outcome,
) -> bool {
    match poll_queue::defer(&state.db, &reference.binding.job_id, until) {
        Ok(None) => false,
        Ok(Some(code)) if code == "policy_refusal" => {
            let policy =
                content_policy_violation_error(br#"{"error":{"code":"content_policy_violation"}}"#);
            outcome.response = Ok(upstream_http::Response {
                status: policy.status,
                content_type: policy.content_type,
                body: policy.body,
                retry_after: None,
                wire: None,
            });
            true
        }
        _ => true,
    }
}

fn eligible(outcome: &inference_stream::Outcome) -> bool {
    match &outcome.response {
        Ok(response) if is_content_moderation_refusal(&response.body) => false,
        Ok(response) => {
            outcome.upstream_failed.is_none()
                && ((200..300).contains(&response.status)
                    || matches!(response.status, 408 | 429 | 500..=599))
        }
        Err(upstream_http::Error::Transport { .. }) => true,
        _ => false,
    }
}
