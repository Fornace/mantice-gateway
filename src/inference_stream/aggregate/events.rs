use super::*;

pub(super) fn data_events(body: &[u8]) -> Vec<Json> {
    crate::sse::Frames::new()
        .push(body)
        .iter()
        .filter_map(|frame| crate::sse::payload(&String::from_utf8_lossy(frame)))
        .filter_map(|payload| Json::parse(payload.as_bytes()).ok())
        .collect()
}
