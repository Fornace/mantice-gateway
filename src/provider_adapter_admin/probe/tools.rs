use crate::*;

use super::{SENTINEL, chat_text, request_body};

fn declaration() -> Json {
    object([
        ("type", Json::string("function")),
        (
            "function",
            object([
                ("name", Json::string("mantice_adapter_probe")),
                (
                    "description",
                    Json::string("Return the supplied probe token."),
                ),
                (
                    "parameters",
                    object([
                        ("type", Json::string("object")),
                        (
                            "properties",
                            object([("token", object([("type", Json::string("string"))]))]),
                        ),
                        ("required", Json::Array(vec![Json::string("token")])),
                    ]),
                ),
            ]),
        ),
    ])
}

pub(super) fn run(
    state: &AppState,
    config: &ProviderConfig,
    params: Option<&Json>,
    model: &str,
    adapter: &Arc<provider_adapters::CompiledAdapter>,
) -> Result<(bool, String), String> {
    let first = object([
        ("model", Json::string(model)),
        (
            "messages",
            Json::Array(vec![object([
                ("role", Json::string("user")),
                (
                    "content",
                    Json::Array(vec![object([
                        ("type", Json::string("text")),
                        (
                            "text",
                            Json::string(format!(
                                "Call mantice_adapter_probe with token {SENTINEL}."
                            )),
                        ),
                    ])]),
                ),
            ])]),
        ),
        ("tools", Json::Array(vec![declaration()])),
        (
            "tool_choice",
            object([
                ("type", Json::string("function")),
                (
                    "function",
                    object([("name", Json::string("mantice_adapter_probe"))]),
                ),
            ]),
        ),
        ("max_tokens", Json::number(256)),
        ("stream", Json::Bool(false)),
    ]);
    let (response, api, first_request) =
        request_body(state, config, params, model, adapter, first)?;
    let first_wire_response = String::from_utf8_lossy(&response.body)
        .chars()
        .take(3_000)
        .collect::<String>();
    let Ok(mut parsed) = Json::parse(&response.body) else {
        return Ok((
            false,
            format!("first_request={first_request}\nfirst_response={first_wire_response}"),
        ));
    };
    if api != "openai-responses" {
        provider_adapters::adapt_response(&mut parsed, adapter, &api);
    }
    let message = parsed
        .get("choices")
        .and_then(Json::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .cloned()
        .unwrap_or(Json::Null);
    let call = message
        .get("tool_calls")
        .and_then(Json::as_array)
        .and_then(|calls| calls.first());
    let call_id = call
        .and_then(|call| call.get("id"))
        .and_then(Json::as_str)
        .map(str::to_string);
    let name = call
        .and_then(|call| call.get("function"))
        .and_then(|function| function.get("name"))
        .and_then(Json::as_str)
        .map(str::to_string);
    let first_raw = parsed.encode().chars().take(3_000).collect::<String>();
    let Some(call_id) = call_id else {
        return Ok((
            false,
            format!("first_request={first_request}\nfirst_response={first_raw}"),
        ));
    };
    if name.as_deref() != Some("mantice_adapter_probe") {
        return Ok((
            false,
            format!("first_request={first_request}\nfirst_response={first_raw}"),
        ));
    }
    let second = object([
        ("model", Json::string(model)),
        (
            "messages",
            Json::Array(vec![
                object([
                    ("role", Json::string("user")),
                    ("content", Json::string("Use the probe tool.")),
                ]),
                message,
                object([
                    ("role", Json::string("tool")),
                    ("tool_call_id", Json::string(call_id)),
                    (
                        "content",
                        Json::Array(vec![object([
                            ("type", Json::string("text")),
                            ("text", Json::string(SENTINEL)),
                        ])]),
                    ),
                ]),
                object([
                    ("role", Json::string("user")),
                    (
                        "content",
                        Json::string(format!("Reply with exactly {SENTINEL}.")),
                    ),
                ]),
            ]),
        ),
        ("tools", Json::Array(vec![declaration()])),
        ("max_tokens", Json::number(256)),
        ("stream", Json::Bool(false)),
    ]);
    let (response, api, second_request) =
        request_body(state, config, params, model, adapter, second)?;
    let raw = String::from_utf8_lossy(&response.body)
        .chars()
        .take(3_000)
        .collect::<String>();
    let Ok(mut parsed) = Json::parse(&response.body) else {
        return Ok((
            false,
            format!(
                "first_request={first_request}\nfirst_response={first_raw}\nsecond_request={second_request}\nsecond_response={raw}"
            ),
        ));
    };
    if api != "openai-responses" {
        provider_adapters::adapt_response(&mut parsed, adapter, &api);
    }
    let text = chat_text(&parsed);
    Ok((
        (200..300).contains(&response.status) && text.trim() == SENTINEL,
        format!(
            "first_request={first_request}\nfirst_response={first_raw}\nsecond_request={second_request}\nsecond_response={raw}"
        ),
    ))
}
