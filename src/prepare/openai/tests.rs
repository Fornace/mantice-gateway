use super::*;

fn provider() -> ProviderConfig {
    ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "test".into(),
        name: "test".into(),
        kind: "openai".into(),
        protocol: "openai".into(),
        base_url: "https://api.example.com/v1".into(),
        auth_kind: "none".into(),
        credential: Json::Null,
        adapters: BTreeMap::new(),
        timeout_ms: 1000,
        enabled: true,
    }
}

fn prepared(body: &Json) -> Json {
    let request = prepare_openai_compatible(
        &provider(),
        ClientShape::OpenAiChat,
        "gpt-test",
        body,
        false,
        None,
    )
    .expect("prepares");
    Json::parse(&request.body).expect("wire json")
}

#[test]
fn streaming_chat_gains_terminal_usage_request() {
    let body = object([
        (
            "messages",
            Json::Array(vec![object([
                ("role", Json::string("user")),
                ("content", Json::string("hi")),
            ])]),
        ),
        ("stream", Json::Bool(true)),
    ]);
    let wire = prepared(&body);
    assert_eq!(
        wire.get("stream_options"),
        Some(&object([("include_usage", Json::Bool(true))]))
    );
}

#[test]
fn session_prompt_cache_key_only_on_true_openai_text_routes() {
    let mut config = provider();
    let messages = Json::Array(vec![object([
        ("role", Json::string("user")),
        ("content", Json::string("hi")),
    ])]);
    config.base_url = "https://api.openai.com/v1".into();
    let chat = object([("messages", messages.clone()), ("stream", Json::Bool(true))]);
    let wire = Json::parse(
        &prepare_openai_compatible(
            &config,
            ClientShape::OpenAiChat,
            "gpt-test",
            &chat,
            false,
            Some("sess-1"),
        )
        .expect("prepares")
        .body,
    )
    .unwrap();
    assert_eq!(
        wire.get("prompt_cache_key").and_then(Json::as_str),
        Some("sess-1")
    );
    let responses = object([("input", Json::string("hi"))]);
    let wire = Json::parse(
        &prepare_openai_compatible(
            &config,
            ClientShape::OpenAiResponses,
            "gpt-test",
            &responses,
            false,
            Some("sess-1"),
        )
        .expect("prepares")
        .body,
    )
    .unwrap();
    assert_eq!(
        wire.get("prompt_cache_key").and_then(Json::as_str),
        Some("sess-1")
    );
    // Caller-owned key wins; compatible providers and absent keys stay untouched.
    let owned = object([
        ("messages", messages.clone()),
        ("prompt_cache_key", Json::string("caller")),
    ]);
    let wire = Json::parse(
        &prepare_openai_compatible(
            &config,
            ClientShape::OpenAiChat,
            "gpt-test",
            &owned,
            false,
            Some("sess-1"),
        )
        .expect("prepares")
        .body,
    )
    .unwrap();
    assert_eq!(
        wire.get("prompt_cache_key").and_then(Json::as_str),
        Some("caller")
    );
    config.base_url = "https://api.deepseek.com/v1".into();
    let wire = Json::parse(
        &prepare_openai_compatible(
            &config,
            ClientShape::OpenAiChat,
            "gpt-test",
            &chat,
            false,
            Some("sess-1"),
        )
        .expect("prepares")
        .body,
    )
    .unwrap();
    assert_eq!(wire.get("prompt_cache_key"), None);
    config.base_url = "https://api.openai.com/v1".into();
    let wire = Json::parse(
        &prepare_openai_compatible(
            &config,
            ClientShape::OpenAiChat,
            "gpt-test",
            &chat,
            false,
            None,
        )
        .expect("prepares")
        .body,
    )
    .unwrap();
    assert_eq!(wire.get("prompt_cache_key"), None);
}

#[test]
fn caller_stream_options_win_and_unstreamed_bodies_are_untouched() {
    let explicit = object([
        ("messages", Json::Array(Vec::new())),
        ("stream", Json::Bool(true)),
        (
            "stream_options",
            object([("include_usage", Json::Bool(false))]),
        ),
    ]);
    assert_eq!(
        prepared(&explicit).get("stream_options"),
        Some(&object([("include_usage", Json::Bool(false))]))
    );
    let merged = object([
        ("messages", Json::Array(Vec::new())),
        ("stream", Json::Bool(true)),
        (
            "stream_options",
            object([("slow_stream", Json::Bool(true))]),
        ),
    ]);
    let options = prepared(&merged)
        .get("stream_options")
        .cloned()
        .expect("merged options");
    assert_eq!(options.get("include_usage"), Some(&Json::Bool(true)));
    assert_eq!(options.get("slow_stream"), Some(&Json::Bool(true)));
    for stream in [Json::Bool(false), Json::Null] {
        let unstreamed = object([("messages", Json::Array(Vec::new())), ("stream", stream)]);
        assert_eq!(prepared(&unstreamed).get("stream_options"), None);
    }
}
