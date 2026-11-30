use super::*;

fn wire_effort(body: &mut Json, params: &Json, model: &str) -> Option<String> {
    apply_route_reasoning(
        ClientShape::OpenAiChat,
        body,
        params,
        "",
        "test-provider",
        model,
    );
    body.get("reasoning_effort")
        .and_then(Json::as_str)
        .map(str::to_string)
}

#[test]
fn pinned_route_effort_overrides_caller_request() {
    let mut body = Json::parse(br#"{"reasoning_effort":"max","messages":[]}"#).unwrap();
    let params = Json::parse(br#"{"reasoning_effort":"xhigh"}"#).unwrap();
    let effort = wire_effort(&mut body, &params, "gpt-5.6-sol");
    assert_eq!(effort.as_deref(), Some("xhigh"));
}

#[test]
fn caller_effort_wins_when_route_pins_none() {
    let mut body = Json::parse(br#"{"reasoning_effort":"max","messages":[]}"#).unwrap();
    let params = Json::parse(br#"{}"#).unwrap();
    let effort = wire_effort(&mut body, &params, "gpt-5.6-sol");
    assert_eq!(effort.as_deref(), Some("max"));
}

#[test]
fn default_effort_fills_only_when_caller_omits() {
    let params = Json::parse(br#"{"default_reasoning_effort":"high"}"#).unwrap();
    let mut caller = Json::parse(br#"{"reasoning_effort":"max","messages":[]}"#).unwrap();
    let effort = wire_effort(&mut caller, &params, "gpt-5.6-sol");
    assert_eq!(effort.as_deref(), Some("max"));
    let mut silent = Json::parse(br#"{"messages":[]}"#).unwrap();
    let effort = wire_effort(&mut silent, &params, "gpt-5.6-sol");
    assert_eq!(effort.as_deref(), Some("high"));
}

#[test]
fn gemini_neon_preserves_xhigh_and_maps_max_to_xhigh() {
    let params = Json::parse(br#"{}"#).unwrap();
    let mut xhigh = Json::parse(br#"{"reasoning_effort":"xhigh","messages":[]}"#).unwrap();
    assert_eq!(
        wire_effort(&mut xhigh, &params, "gemini-4-neon-high").as_deref(),
        Some("xhigh")
    );
    assert_eq!(
        xhigh
            .get("thinking")
            .and_then(|t| t.get("thinkingLevel"))
            .and_then(Json::as_str),
        Some("XHIGH")
    );
    let mut max = Json::parse(br#"{"reasoning_effort":"max","messages":[]}"#).unwrap();
    assert_eq!(
        wire_effort(&mut max, &params, "gemini-4-neon-high").as_deref(),
        Some("xhigh")
    );
    let mut carbon = Json::parse(br#"{"reasoning_effort":"xhigh","messages":[]}"#).unwrap();
    assert_eq!(
        wire_effort(&mut carbon, &params, "gemini-4-carbon-high").as_deref(),
        Some("high")
    );
}
