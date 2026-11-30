use crate::{live_events::trace::Trace, *};
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};
mod attempt_policy;
mod capability_repair;
mod error_classifier;
mod execute;
mod failures;
mod helpers;
mod intake;
mod outcome;
pub(crate) mod prepare;
mod rejection_repair;
mod settlement;
use failures::*;
pub(crate) use helpers::provider_config;
use helpers::*;
pub(super) fn handle_inner(
    state: &Arc<AppState>,
    request: HttpRequest,
    path: &str,
    principal: ApiPrincipal,
    mut stream_sink: Option<ClientStreamSink<'_>>,
) -> HttpResponse {
    let _scope = adapter_warnings::Scope::new();
    let has_sink = stream_sink.is_some();
    let mut wrapped = |status, content_type: &str, bytes: &[u8]| {
        let prefix = adapter_warnings::stream_prefix(content_type);
        let sink = stream_sink.as_mut().expect("stream sink supplied");
        if !prefix.is_empty() && !sink(status, content_type, &prefix) {
            return false;
        }
        sink(status, content_type, bytes)
    };
    let mut response = handle_scoped(
        state,
        request,
        path,
        principal,
        if has_sink { Some(&mut wrapped) } else { None },
    );
    adapter_warnings::attach(&mut response);
    response
}

fn handle_scoped(
    state: &Arc<AppState>,
    request: HttpRequest,
    path: &str,
    principal: ApiPrincipal,
    mut stream_sink: Option<ClientStreamSink<'_>>,
) -> HttpResponse {
    let started = Instant::now();
    if deployment_retirement::interrupted() {
        return metering::rejected_before_dispatch(
            state,
            &request,
            error_contract::deployment::response(Some(false)),
        );
    }
    let token_hash = principal.token_hash().map(str::to_owned);
    state.stats.requests.fetch_add(1, Ordering::Relaxed);
    let intake = match intake::intake(
        state,
        &request,
        path,
        token_hash.as_deref(),
        started,
        &mut stream_sink,
    ) {
        Ok(intake) => intake,
        Err(_) if deployment_retirement::interrupted() => {
            return metering::rejected_before_dispatch(
                state,
                &request,
                error_contract::deployment::response(Some(false)),
            );
        }
        Err(response) => return metering::rejected_before_dispatch(state, &request, response),
    };
    execute::run(
        state,
        request,
        path,
        principal,
        stream_sink,
        started,
        token_hash,
        intake,
    )
}
