use crate::*;

pub(crate) fn live_event_cursor(request: &HttpRequest, events: &live_events::LiveEventHub) -> u64 {
    if let Some(cursor) = request
        .headers
        .get("last-event-id")
        .and_then(|value| value.parse::<u64>().ok())
    {
        return cursor;
    }
    let query = request_query(request);
    if let Some(cursor) = query
        .get("cursor")
        .and_then(|value| value.parse::<u64>().ok())
    {
        return cursor;
    }
    let tail = query
        .get("tail")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(200)
        .clamp(1, 2_000);
    events.tail_cursor(tail)
}
pub(crate) fn live_event_snapshot_response(
    events: &live_events::LiveEventHub,
    cursor: u64,
) -> HttpResponse {
    let mut response = HttpResponse::text(200, "text/event-stream", events.snapshot_sse(cursor));
    response.headers.push((
        "Cache-Control".to_string(),
        "no-cache, no-transform".to_string(),
    ));
    response
        .headers
        .push(("X-Accel-Buffering".to_string(), "no".to_string()));
    response
}
