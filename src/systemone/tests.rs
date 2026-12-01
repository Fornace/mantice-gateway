use super::*;

fn request() -> Json {
    Json::parse(
        br#"{"state":"Sconti fino al 70% oggi","model":"systemone","questions":{
                "urgency":{"type":"noul","instructions":"time bound?"},
                "tone":{"type":"choice","criteria":{"promo":"a sale","service":"terms"}},
                "loudness":{"type":"score","criteria":["quiet","loud"]}}}"#,
    )
    .expect("request parses")
}

#[test]
fn accepts_a_complete_answer_body() {
    let body = Json::parse(
            br#"{"model":"jev-latest","answers":{
                "urgency":{"type":"noul","noul":0.91},
                "tone":{"type":"choice","choice":"promo","confidence":0.8,"probabilities":{"promo":0.8,"service":0.2}},
                "loudness":{"type":"score","score":0.6,"confidence":0.7,"legend":{"0":"quiet","1":"loud"},"probabilities":{"0":0.4,"1":0.6}}},
                "usage":{"input_tokens":10,"output_tokens":3}}"#,
        )
        .expect("body parses");
    assert_eq!(validate_answers(&request(), &body), Ok(()));
}

#[test]
fn rejects_a_dropped_answer() {
    let body =
        Json::parse(br#"{"answers":{"urgency":{"type":"noul","noul":0.9}}}"#).expect("body parses");
    let error = validate_answers(&request(), &body).expect_err("missing answers fail");
    assert!(error.contains("is missing from the answer body"), "{error}");
}

#[test]
fn rejects_a_retyped_answer_and_an_out_of_range_score() {
    let retyped = Json::parse(
            br#"{"answers":{"urgency":{"type":"choice","choice":"promo"},"tone":{"type":"choice","choice":"promo","confidence":0.8,"probabilities":{"promo":0.8,"service":0.2}},"loudness":{"type":"score","score":1.0,"confidence":0.7,"probabilities":{"0":0.5,"1":0.5}}}}"#,
        )
        .expect("body parses");
    let error = validate_answers(&request(), &retyped).expect_err("retyped answer fails");
    assert!(error.contains("answer urgency has type choice"), "{error}");

    let out_of_range = Json::parse(
            br#"{"answers":{"urgency":{"type":"noul","noul":0.9},"tone":{"type":"choice","choice":"promo","confidence":0.8,"probabilities":{"promo":0.8,"service":0.2}},"loudness":{"type":"score","score":7.5,"confidence":0.7,"probabilities":{"0":0.5,"1":0.5}}}}"#,
        )
        .expect("body parses");
    let error = validate_answers(&request(), &out_of_range).expect_err("score range fails");
    assert!(error.contains("outside the 2 levels"), "{error}");
}

#[test]
fn rejects_an_invented_choice() {
    let body = Json::parse(
            br#"{"answers":{"urgency":{"type":"noul","noul":0.9},"tone":{"type":"choice","choice":"luxury","confidence":0.8,"probabilities":{"promo":0.8,"service":0.2}},"loudness":{"type":"score","score":1.0,"confidence":0.7,"probabilities":{"0":0.5,"1":0.5}}}}"#,
        )
        .expect("body parses");
    let error = validate_answers(&request(), &body).expect_err("invented choice fails");
    assert!(error.contains("did not offer"), "{error}");
}

#[test]
fn request_validation_names_the_field() {
    let missing_state =
        Json::parse(br#"{"model":"systemone","questions":{"a":{"type":"noul"}}}"#).expect("parses");
    assert_eq!(
        validate_request(&missing_state),
        Err("state is required".to_string())
    );

    let bad_type =
        Json::parse(br#"{"state":"x","model":"systemone","questions":{"a":{"type":"rating"}}}"#)
            .expect("parses");
    let error = validate_request(&bad_type).expect_err("unknown primitive fails");
    assert!(error.contains("question a has type rating"), "{error}");

    let no_criteria =
        Json::parse(br#"{"state":"x","model":"systemone","questions":{"a":{"type":"choice"}}}"#)
            .expect("parses");
    let error = validate_request(&no_criteria).expect_err("choice without criteria fails");
    assert!(error.contains("question a (choice)"), "{error}");
}

#[test]
fn only_a_provider_that_declares_systemone_can_serve_it() {
    let mut config = ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "typesafe-jev".to_string(),
        name: "TypeSafe Jev".to_string(),
        kind: "openai".to_string(),
        protocol: "openai".to_string(),
        base_url: "https://api.typesafe.ai/v1".to_string(),
        auth_kind: "bearer".to_string(),
        credential: Json::Null,
        adapters: BTreeMap::new(),
        timeout_ms: 0,
        enabled: true,
    };
    assert!(
        !provider_supports_shape(&config, ClientShape::SystemOne),
        "a provider with no System One transport must not receive questions"
    );
    config.adapters.insert(
        "jev-latest".to_string(),
        Json::parse(br#"{"request":{"transport":{"systemone":{"path":"/systemone"}}}}"#)
            .expect("adapter parses"),
    );
    assert!(provider_supports_shape(&config, ClientShape::SystemOne));
    assert!(
        provider_supports_shape(&config, ClientShape::OpenAiChat),
        "declaring System One must not change how chat shapes route"
    );
}

#[test]
fn the_systemone_path_is_canonical() {
    assert_eq!(canonical_api_path("/systemone"), PATH);
    assert_eq!(canonical_api_path(PATH), PATH);
}

#[test]
fn a_non_json_body_is_rejected_before_a_route_is_chosen() {
    let error = validate_request_body(b"{not json").expect_err("invalid JSON fails");
    assert!(error.starts_with("invalid JSON"), "{error}");
}
