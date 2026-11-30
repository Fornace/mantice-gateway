use std::sync::Arc;

use crate::*;

pub(crate) fn handle(
    state: &Arc<AppState>,
    request: HttpRequest,
    path: &str,
    principal: ApiPrincipal,
) -> HttpResponse {
    if path == crate::media_tasks::MEDIA_TASKS_PATH {
        return media_tasks::handle_submission(state, request, principal);
    }
    inference::handle_inner(state, request, path, principal, None)
}

pub(crate) fn handle_stream(
    state: &Arc<AppState>,
    request: HttpRequest,
    path: &str,
    principal: ApiPrincipal,
    sink: &mut dyn FnMut(u16, &str, &[u8]) -> bool,
) -> Option<HttpResponse> {
    let shape = if path == "/v1/responses" {
        ClientShape::OpenAiResponses
    } else {
        ClientShape::OpenAiChat
    };
    let wants_event_stream = request_wants_event_stream(&request);
    let response = inference::handle_inner(state, request, path, principal, Some(sink));
    let response = adapt_error_for_client(shape, wants_event_stream, response);
    (response.status != 0).then_some(response)
}
