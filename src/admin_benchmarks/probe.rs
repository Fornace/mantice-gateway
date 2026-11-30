use crate::*;

pub(crate) const SAFE_APIS: [&str; 7] = [
    "chat",
    "responses",
    "anthropic",
    "completions",
    "embeddings",
    "image",
    "speech",
];

pub(crate) fn request(state: &Arc<AppState>, path: &str, body: Json) -> (u16, u64, Json) {
    let started = Instant::now();
    let response = inference_entry::handle(
        state,
        HttpRequest {
            method: "POST".into(),
            path: path.into(),
            headers: HashMap::new(),
            body: body.encode().into_bytes(),
        },
        path,
        ApiPrincipal::Internal,
    );
    let elapsed = started.elapsed().as_millis() as u64;
    let parsed = Json::parse(&response.body)
        .unwrap_or_else(|_| Json::string(String::from_utf8_lossy(&response.body)));
    (response.status, elapsed, parsed)
}

pub(crate) fn tiny_request(api: &str, model: &str) -> (&'static str, Json) {
    match api {
        "responses" => (
            "/v1/responses",
            object([
                ("model", Json::string(model)),
                ("input", Json::string("Reply OK")),
                ("max_output_tokens", Json::number(8)),
            ]),
        ),
        "anthropic" => (
            "/v1/messages",
            object([
                ("model", Json::string(model)),
                ("max_tokens", Json::number(8)),
                (
                    "messages",
                    Json::Array(vec![object([
                        ("role", Json::string("user")),
                        ("content", Json::string("Reply OK")),
                    ])]),
                ),
            ]),
        ),
        "completions" => (
            "/v1/completions",
            object([
                ("model", Json::string(model)),
                ("prompt", Json::string("Reply OK")),
                ("max_tokens", Json::number(8)),
            ]),
        ),
        "embeddings" => (
            "/v1/embeddings",
            object([
                ("model", Json::string(model)),
                ("input", Json::string("probe")),
            ]),
        ),
        "image" => (
            "/v1/images/generations",
            object([
                ("model", Json::string(model)),
                ("prompt", Json::string("a black dot")),
                ("n", Json::number(1)),
            ]),
        ),
        "speech" => (
            "/v1/audio/speech",
            object([
                ("model", Json::string(model)),
                ("input", Json::string("OK")),
                ("voice", Json::string("alloy")),
            ]),
        ),
        _ => (
            "/v1/chat/completions",
            object([
                ("model", Json::string(model)),
                (
                    "messages",
                    Json::Array(vec![object([
                        ("role", Json::string("user")),
                        ("content", Json::string("Reply OK")),
                    ])]),
                ),
                ("max_tokens", Json::number(8)),
            ]),
        ),
    }
}

pub(crate) fn status_class(status: u16) -> &'static str {
    if (200..300).contains(&status) {
        "supported"
    } else if matches!(status, 400 | 404 | 405 | 415 | 422) {
        "unsupported"
    } else {
        "unknown"
    }
}
