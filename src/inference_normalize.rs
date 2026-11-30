use super::*;

pub(super) fn normalize(
    state: &AppState,
    shape: ClientShape,
    stream_requested: bool,
    can_stream: bool,
    prepared: PreparedRequest,
    response: CurlResponse,
    model: &str,
) -> HttpResponse {
    let mut normalized =
        normalize_response(state, shape, stream_requested, prepared, response, model);
    if stream_requested && !can_stream {
        normalized.headers.push((
            "X-Mantice-Streaming".to_string(),
            "buffered-fallback".to_string(),
        ));
    }
    normalized
}
