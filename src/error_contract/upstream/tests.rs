use super::*;

const NOW: u64 = 1_789_309_951;

fn attempt(stage: &'static str, status: u16, error: &str) -> AttemptOutcome {
    AttemptOutcome {
        provider_id: "openai-plan-info".to_string(),
        deployment_id: "dep-info-reasoning".to_string(),
        upstream_model: "gpt-5.6-sol".to_string(),
        stage,
        status,
        error: error.to_string(),
        retry_after: None,
    }
}

/// The exact plan that produced the opaque 502 on 2026-09-13: six routes,
/// six different reasons, one of which the old body was able to show.
fn exhausted_plan() -> Vec<AttemptOutcome> {
    vec![
        attempt(
            "attempted",
            429,
            r#"{"error":{"type":"usage_limit_reached","message":"The usage limit has been reached","plan_type":"self_serve_business_prolite","resets_at":1789805665}}"#,
        ),
        attempt(
            "attempted",
            403,
            r#"{"error":{"message":"Access to model denied.","type":"AccessDenied.Unpurchased","code":"AccessDenied.Unpurchased"}}"#,
        ),
        attempt(
            "quarantined",
            429,
            r#"{"error":{"code":"1310","message":"Weekly/Monthly Limit Exhausted. Your limit will reset at 2026-09-17 15:56:16"}}"#,
        ),
    ]
}

fn details(response: &HttpResponse) -> Json {
    Json::parse(&response.body)
        .expect("valid json")
        .get("error")
        .and_then(|error| error.get("details"))
        .cloned()
        .expect("details present")
}

#[test]
fn every_route_is_reported_not_only_the_last_error() {
    let plan = exhausted_plan();
    let response = upstream_failed_error("last one wins the message", &plan, NOW);
    assert_eq!(response.status, 502);
    let details = details(&response);
    assert_eq!(details.get("routes_failed").and_then(Json::as_u64), Some(1));
    let routes = details
        .get("routes")
        .and_then(Json::as_array)
        .expect("routes array");
    assert_eq!(routes.len(), 3);
    let kinds = routes
        .iter()
        .filter_map(|route| {
            route
                .get("diagnosis")
                .and_then(|d| d.get("kind"))
                .and_then(Json::as_str)
        })
        .collect::<Vec<_>>();
    assert_eq!(kinds, ["quota_exhausted", "entitlement", "quota_exhausted"]);
    // A skipped route still says why it was skipped.
    assert_eq!(
        routes[2].get("stage").and_then(Json::as_str),
        Some("quarantined")
    );
}

#[test]
fn the_raw_body_is_kept_next_to_the_reading_of_it() {
    let plan = exhausted_plan();
    let response = upstream_failed_error("x", &plan, NOW);
    let routes = details(&response);
    let first = &routes.get("routes").and_then(Json::as_array).unwrap()[0];
    assert!(
        first
            .get("raw")
            .and_then(Json::as_str)
            .is_some_and(|raw| raw.contains("usage_limit_reached")),
        "raw upstream body must survive"
    );
    assert_eq!(
        first
            .get("diagnosis")
            .and_then(|d| d.get("reset_at"))
            .and_then(Json::as_u64),
        Some(1_789_805_665)
    );
}

#[test]
fn a_quota_deadline_never_becomes_a_retry_after_header() {
    let plan = exhausted_plan();
    let response = upstream_failed_error("x", &plan, NOW);
    assert!(
        !response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("retry-after")),
        "days-away quota resets must not be advertised as a retry delay"
    );
    // The soonest quota reset in the plan wins, so a caller learns when the
    // group first becomes usable again -- here the Z.AI stamp resolved in
    // our zone (2026-09-17 13:56 UTC), not the OpenAI plan six days out.
    let details = details(&response);
    let soonest = details
        .get("quota_reset_at")
        .and_then(Json::as_u64)
        .expect("a quota deadline");
    assert!(
        soonest < 1_789_805_665,
        "soonest reset should win: {soonest}"
    );
    assert_eq!(
        soonest,
        crate::routing::provider_error_reset_for_test("2026-09-17 15:56:16")
    );
}

#[test]
fn a_real_throttle_does_set_retry_after() {
    let mut throttled = attempt(
        "attempted",
        429,
        r#"{"error":{"message":"Too many requests","type":"rate_limit_error"}}"#,
    );
    throttled.retry_after = Some("90".to_string());
    let response = upstream_failed_error("x", &[throttled], NOW);
    assert!(
        response
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("retry-after") && value == "90")
    );
}

#[test]
fn an_empty_plan_keeps_the_original_flat_body() {
    let response = upstream_failed_error("nothing attempted", &[], NOW);
    let body = Json::parse(&response.body).expect("valid json");
    let error = body.get("error").expect("error");
    assert_eq!(
        error.get("message").and_then(Json::as_str),
        Some("all providers failed: nothing attempted")
    );
    assert!(error.get("details").is_none());
}

/// The 2026-10-10 role-tool storm shape: two Anthropic routes, both
/// answering 400 invalid_request_error, wrapped in a 502 that made pi
/// retry the identical body through every route until nginx throttled it.
fn all_bad_request_plan() -> Vec<AttemptOutcome> {
    vec![
        attempt(
            "attempted",
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"messages: Unexpected role \"tool\". Allowed roles are \"user\", \"assistant\" or \"system\"."}}"#,
        ),
        attempt(
            "attempted",
            400,
            r#"{"error":{"message":"max_tokens is required","type":"invalid_request_error"}}"#,
        ),
    ]
}

#[test]
fn all_bad_request_plans_answer_400_terminal_not_502() {
    let plan = all_bad_request_plan();
    let response = upstream_failed_error("Unexpected role \"tool\"", &plan, NOW);
    assert_eq!(response.status, 400);
    let body = Json::parse(&response.body).expect("valid json");
    let error = body.get("error").expect("error");
    assert_eq!(
        error.get("type").and_then(Json::as_str),
        Some("invalid_request_error")
    );
    assert_eq!(
        error.get("code").and_then(Json::as_str),
        Some("upstream_rejected_request")
    );
    assert_eq!(error.get("retryable"), Some(&Json::Bool(false)));
    // The full routes payload survives the status change.
    let routes = error
        .get("details")
        .and_then(|details| details.get("routes"))
        .and_then(Json::as_array)
        .expect("routes array");
    assert_eq!(routes.len(), 2);
    for route in routes {
        let diagnosis = route.get("diagnosis").expect("diagnosis");
        assert_eq!(
            diagnosis.get("kind").and_then(Json::as_str),
            Some("bad_request")
        );
        assert_eq!(
            diagnosis.get("action").and_then(Json::as_str),
            Some("fix_request")
        );
        assert_eq!(diagnosis.get("retryable"), Some(&Json::Bool(false)));
    }
    assert!(
        !response
            .headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("retry-after")),
        "a terminal rejection must not advertise a retry delay"
    );
}

#[test]
fn mixed_failure_plans_keep_the_502_and_no_retryable_flag() {
    let mut plan = all_bad_request_plan();
    plan.push(attempt(
        "attempted",
        429,
        r#"{"error":{"message":"Too many requests","type":"rate_limit_error"}}"#,
    ));
    let response = upstream_failed_error("x", &plan, NOW);
    assert_eq!(response.status, 502);
    let body = Json::parse(&response.body).expect("valid json");
    let error = body.get("error").expect("error");
    assert_eq!(
        error.get("code").and_then(Json::as_str),
        Some("upstream_failed")
    );
    assert!(error.get("retryable").is_none());
}
