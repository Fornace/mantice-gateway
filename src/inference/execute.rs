use super::*;
mod begin;
mod candidate_request;
mod capacity;
mod http_rejection;
mod metered;
mod minimax;
mod retry;
mod transport;
#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    state: &Arc<AppState>,
    request: HttpRequest,
    path: &str,
    principal: ApiPrincipal,
    mut stream_sink: Option<ClientStreamSink<'_>>,
    started: Instant,
    token_hash: Option<String>,
    intake: intake::Intake<'_>,
) -> HttpResponse {
    let intake::Intake {
        shape,
        client_shape,
        mut body,
        native_body,
        client_anthropic_beta,
        multipart_content_type,
        systemone_headers,
        requested_model,
        stream_requested,
        input_tokens,
        session_key,
        signature_scope,
        mut candidates,
        mut route_facts,
        trace,
        mut recovery,
        gateway_task_id,
    } = intake;
    let request_body = intake::retained_upload(request, body.is_some());
    let mut last_error = String::new();
    let mut reports = metered::Reports::default();
    let mut attempted_routes = 0_u64;
    let mut quarantined_routes = 0_u64;
    let mut preparation_failures = 0_u64;
    let mut misses = outcome::Misses::default();
    let mut best_input_limit: Option<u64> = None;
    let mut client_stream_started = false;
    let mut index = 0_usize;
    let mut policy = attempt_policy::AttemptPolicy::new(candidates.len());
    if let Err(response) = policy.constrain_request(body.as_ref()) {
        return response;
    }
    let mut retryable_failures = false;
    let mut preferred_tier = retry::tier_of(&candidates[0]);
    loop {
        while let Some((candidate, attempt)) =
            policy.next(state, &candidates, &mut index, &trace, &mut last_error)
        {
            if retryable_failures
                && policy.has_capacity()
                && retry::tier_grace_available(state, &trace, started, preferred_tier, &candidate)
            {
                break; // R3b: grace may recover the cooling preferred tier.
            }
            preferred_tier = retry::tier_of(&candidate);
            let mut config = provider_config(&candidate);
            let model = effective_upstream_model(&candidate.deployment.config, &requested_model);
            config.timeout_ms = plugin::active_plugin()
                .timeout_ms(&config, &model, config.timeout_ms)
                .unwrap_or(config.timeout_ms);
            let prepared = candidate_request::prepare(candidate_request::Input {
                state,
                principal: &principal,
                config: &config,
                candidate: &candidate,
                shape,
                model: &model,
                body: body.as_ref(),
                native: native_body.as_ref(),
                client_anthropic_beta: client_anthropic_beta.as_deref(),
                systemone_headers: &systemone_headers,
                session_key: session_key.as_deref(),
                signature_scope: signature_scope.as_deref(),
                multipart_content_type: multipart_content_type.as_ref(),
                path,
                request_body: &request_body,
                trace: &trace,
                attempt,
                started,
            });
            let (prepared, response_job) = match prepared {
                Ok(Ok(prepared)) => prepared,
                Ok(Err(message)) => {
                    last_error = message;
                    preparation_failures += 1;
                    continue;
                }
                Err(mut response) => {
                    reports.attach(&mut response, trace.request_id(), true);
                    return response;
                }
            };
            reports.image_price = candidate_image_charge(&candidate, &prepared);
            let Some((route_key, route_generation)) = begin::claim(begin::BeginInput {
                state,
                candidate: &candidate,
                model: &model,
                attempt,
                last_error: &mut last_error,
                quarantined_routes: &mut quarantined_routes,
                attempted_routes: &mut attempted_routes,
                best_input_limit: &mut best_input_limit,
                trace: &trace,
            }) else {
                continue;
            };
            let mut settlement = settlement::Settlement {
                state,
                candidate: &candidate,
                route_key: &route_key,
                model: &model,
                attempt,
                latency: 0,
                shape: client_shape,
                started,
                trace: &trace,
            };
            let video_submission =
                match minimax::submission(&settlement, gateway_task_id.as_deref(), &principal) {
                    Ok(submission) => submission,
                    Err(response) => return response,
                };
            let upstream_outcome = match settlement.send(
                &prepared,
                &config,
                inference_stream::Settings {
                    signature_scope: signature_scope.clone(),
                    ..inference_stream::Settings::new(state, client_shape, candidate.delivery)
                },
                stream_requested,
                &mut stream_sink,
                response_job.as_ref(),
                &mut last_error,
                &mut |s, outcome| {
                    reports.observe(body.as_ref(), s, outcome, &principal, &requested_model)
                },
                video_submission.as_ref(),
            ) {
                Ok(settlement::Sent::Outcome(outcome)) => *outcome,
                Ok(settlement::Sent::Retry) => continue,
                Err(mut response) => {
                    reports.attach(&mut response, trace.request_id(), true);
                    return response;
                }
            };
            let latency = settlement.latency;
            recovery.observe(&upstream_outcome);
            let inference_stream::Outcome {
                response: upstream,
                streaming: can_stream,
                committed: stream_committed,
                started: stream_started,
                upstream_failed,
                signature_error: _,
                usage_frames: _,
                completed: _,
            } = upstream_outcome;
            client_stream_started |= stream_started;
            if upstream_failed.is_some() || upstream.is_ok() {
                retryable_failures |= upstream
                    .as_ref()
                    .is_ok_and(|response| matches!(response.status, 408 | 429 | 500..=599));
            }
            match upstream {
                Ok(response) if (200..300).contains(&response.status) => {
                    // Native Anthropic final responses stay verbatim: headers only.
                    let include_report_body = !native_anthropic(&prepared, client_shape);
                    match outcome::success(
                        outcome::Success {
                            state,
                            config_id: &config.id,
                            candidate: &candidate,
                            route: (&route_key, route_generation),
                            model: &model,
                            requested_model: &requested_model,
                            token_hash: token_hash.as_deref(),
                            principal: &principal,
                            gateway_task_id: gateway_task_id.as_deref(),
                            attempt,
                            latency,
                            started,
                            input_tokens,
                            client_shape,
                            stream_requested,
                            can_stream,
                            stream_committed,
                            client_stream_started,
                            upstream_failed,
                            more_candidates: index < candidates.len(),
                            request: body.as_ref(),
                        },
                        prepared,
                        response,
                        &mut stream_sink,
                        &trace,
                    ) {
                        Ok(mut response) => {
                            reports.attach(&mut response, trace.request_id(), include_report_body);
                            return recovery.finish(
                                state,
                                &candidate,
                                &requested_model,
                                response,
                                stream_committed,
                            );
                        }
                        Err(error) => {
                            last_error = error;
                            continue;
                        }
                    }
                }
                Ok(response) if response.wire.as_ref().is_some_and(|wire| wire.terminal) => {
                    let mut response = capacity::transport_terminal(&settlement, response);
                    reports.attach(&mut response, trace.request_id(), true);
                    return response;
                }
                Ok(response) if capacity::is_fal_edit_terminal(&config.kind, &model) => {
                    let mut response = capacity::fal_edit_terminal(&settlement, response);
                    reports.attach(&mut response, trace.request_id(), true);
                    return response;
                }
                Ok(response) if video_submission.is_some() => {
                    let mut response = minimax::rejected(&settlement, response);
                    reports.attach(&mut response, trace.request_id(), true);
                    return response;
                }
                Ok(response) => {
                    if let Some(mut response) = http_rejection::recover_then_handle(
                        http_rejection::RecoverInput {
                            rejection: http_rejection::Rejection {
                                settlement: &settlement,
                                config: &config,
                                route_generation,
                                requested_model: &requested_model,
                                token_hash: token_hash.as_deref(),
                                input_tokens,
                                more_candidates: index < candidates.len(),
                                stream_started: client_stream_started,
                                stream_sink: &mut stream_sink,
                                client_shape,
                            },
                            candidates: &mut candidates,
                            index,
                            body: &mut body,
                            misses: &mut misses,
                        },
                        response,
                        &mut last_error,
                    ) {
                        reports.attach(&mut response, trace.request_id(), true);
                        return response;
                    }
                }
                Err(upstream_http::Error::ClientWrite) => {
                    return transport::disconnected(transport::DisconnectInput {
                        state,
                        candidate: &candidate,
                        route_key: &route_key,
                        config_id: &config.id,
                        requested_model: &requested_model,
                        model: &model,
                        attempt,
                        token_hash,
                        input_tokens,
                        latency,
                        started,
                        trace: &trace,
                    });
                }
                Err(
                    err @ (upstream_http::Error::AllocationFailed
                    | upstream_http::Error::HeadersTooLarge { .. }),
                ) => {
                    return capacity::settle(capacity::CapacityInput {
                        state,
                        candidate: &candidate,
                        route_key: &route_key,
                        config_id: &config.id,
                        requested_model: &requested_model,
                        model: &model,
                        attempt,
                        token_hash,
                        input_tokens,
                        latency,
                        started,
                        trace: &trace,
                        stream_sink: &mut stream_sink,
                        client_shape,
                        client_stream_started,
                        error: err,
                    });
                }
                Err(upstream_http::Error::InvalidRequest(error)) => {
                    last_error = invalid_upstream_request(
                        state, &candidate, &route_key, &model, attempt, latency, &trace, &error,
                    );
                    preparation_failures = preparation_failures.saturating_add(1);
                }
                Err(error) => {
                    let (code, message, phase) = transport::parts(error);
                    let (error, connect_only) = match transport::settle(transport::TransportInput {
                        state,
                        candidate: &candidate,
                        route_key: &route_key,
                        config_id: &config.id,
                        requested_model: &requested_model,
                        model: &model,
                        attempt,
                        token_hash: token_hash.clone(),
                        input_tokens,
                        latency,
                        started,
                        trace: &trace,
                        stream_sink: &mut stream_sink,
                        client_shape,
                        stream_committed,
                        code,
                        message: &message,
                        phase,
                        route_generation,
                    }) {
                        Ok(result) => result,
                        Err(mut response) => {
                            reports.attach(&mut response, trace.request_id(), true);
                            return response;
                        }
                    };
                    last_error = error;
                    retryable_failures |= connect_only || !stream_committed;
                }
            }
        }
        let plan = match retry::select(retry::RetryInput {
            retryable_failures,
            state,
            session_key: session_key.as_deref(),
            requested_model: &requested_model,
            shape,
            stream_requested,
            body: body.as_ref(),
            recovery: &mut recovery,
            stream_sink: &mut stream_sink,
            started,
            trace: &trace,
            attempted_routes,
            has_capacity: policy.has_capacity(),
            token_hash: token_hash.clone(),
            input_tokens,
        }) {
            Ok(Some(plan)) => plan,
            Ok(None) => break,
            Err(mut response) => {
                reports.attach(&mut response, trace.request_id(), true);
                return response;
            }
        };
        route_facts = plan.facts;
        if plan.candidates.is_empty() {
            break;
        }
        candidates = plan.candidates;
        index = 0;
    }
    let mut response = outcome::routes_exhausted(
        state,
        &requested_model,
        token_hash,
        input_tokens,
        started,
        attempted_routes,
        quarantined_routes,
        preparation_failures,
        &misses,
        best_input_limit,
        &route_facts,
        &last_error,
        client_shape,
        client_stream_started,
        &mut stream_sink,
        &trace,
    );
    reports.attach(&mut response, trace.request_id(), true);
    response
}
