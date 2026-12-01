use super::*;

fn prepared(body: &str) -> Result<Json, String> {
    let config = ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "minimax-direct".into(),
        name: "minimax-direct".into(),
        kind: "minimax".into(),
        protocol: "openai".into(),
        base_url: "https://api.minimax.io".into(),
        auth_kind: "none".into(),
        credential: Json::Null,
        adapters: BTreeMap::new(),
        timeout_ms: 1000,
        enabled: true,
    };
    let body = Json::parse(body.as_bytes()).unwrap();
    let request = prepare(&config, H3_MAX_MODEL, &body)?;
    Ok(Json::parse(&request.body).unwrap())
}

fn field<'a>(body: &'a Json, key: &str) -> Option<&'a str> {
    body.get(key).and_then(Json::as_str)
}

#[test]
fn h3_max_route_keeps_768p_on_h3_max_with_expansion() {
    let body = prepared(r#"{"prompt":"a quiet bay","resolution":"768P","duration":5,"prompt_expansion_mode":"disabled"}"#).unwrap();
    assert_eq!(field(&body, "model"), Some(H3_MAX_MODEL));
    let extra = body.get("extra").unwrap();
    assert_eq!(field(extra, "prompt_expansion_mode"), Some("disabled"));
}

#[test]
fn two_k_runs_on_h3_without_extra() {
    let body =
        prepared(r#"{"prompt":"a quiet bay","resolution":"2K","duration":4,"ratio":"9:16"}"#)
            .unwrap();
    assert_eq!(field(&body, "model"), Some(H3_MODEL));
    assert_eq!(field(&body, "resolution"), Some("2K"));
    assert!(body.get("extra").is_none());
}

#[test]
fn two_k_rejects_prompt_expansion() {
    let error = prepared(r#"{"prompt":"a quiet bay","resolution":"2K","duration":5,"prompt_expansion_mode":"disabled"}"#).unwrap_err();
    assert!(error.contains("MiniMax-H3 (2K)"), "{error}");
}

#[test]
fn unsupported_resolution_and_short_h3_max_duration_are_rejected() {
    let error =
        prepared(r#"{"prompt":"a quiet bay","resolution":"1080P","duration":5}"#).unwrap_err();
    assert_eq!(error, RESOLUTION_ERROR);
    let error =
        prepared(r#"{"prompt":"a quiet bay","resolution":"768P","duration":4}"#).unwrap_err();
    assert!(
        error.contains("MiniMax-H3-Max duration must be an integer from 5 through 15"),
        "{error}"
    );
}
