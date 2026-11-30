use super::*;

pub(super) fn messages(body: &Json) -> Result<Vec<Json>, String> {
    let source = body
        .get("messages")
        .and_then(Json::as_array)
        .ok_or("messages array is required")?;
    let mut messages = Vec::new();
    if let Some(system) = body.get("system") {
        messages.push(object([
            ("role", Json::string("system")),
            ("content", content::content(system, false)?),
        ]));
    }
    for message in source {
        let role = content::required(message, "role")?;
        if !matches!(role, "user" | "assistant") {
            return Err("Anthropic role must be user or assistant".into());
        }
        let value = message
            .get("content")
            .ok_or("Anthropic message requires content")?;
        if let Json::String(_) = value {
            messages.push(object([
                ("role", Json::string(role)),
                ("content", value.clone()),
            ]));
            continue;
        }
        let blocks = value
            .as_array()
            .ok_or("Anthropic content must be string or array")?;
        let mut parts = Vec::new();
        let mut calls = Vec::new();
        for block in blocks {
            match block.get("type").and_then(Json::as_str) {
                Some("tool_result") if role == "user" => {
                    if !parts.is_empty() {
                        note("Reordered Anthropic tool results for the serving route");
                    }
                    messages.push(tool_result(block)?);
                }
                Some("tool_use") if role == "assistant" => calls.push(tool_call(block)?),
                _ => {
                    if !calls.is_empty() {
                        note("Grouped Anthropic text and tool calls for the serving route");
                    }
                    if let Some(part) = content::part(block, role == "user")? {
                        parts.push(part);
                    }
                }
            }
        }
        if !parts.is_empty() || !calls.is_empty() || blocks.is_empty() {
            let mut fields = vec![
                ("role", Json::string(role)),
                (
                    "content",
                    if parts.is_empty() && !calls.is_empty() {
                        Json::Null
                    } else {
                        Json::Array(parts)
                    },
                ),
            ];
            if !calls.is_empty() {
                fields.push(("tool_calls", Json::Array(calls)));
            }
            messages.push(object(fields));
        }
    }
    Ok(messages)
}

fn tool_call(block: &Json) -> Result<Json, String> {
    let id = content::required(block, "id")?;
    let name = content::required(block, "name")?;
    let input = block
        .get("input")
        .filter(|v| matches!(v, Json::Object(_)))
        .ok_or("Anthropic tool_use input must be an object")?;
    Ok(object([
        ("id", Json::string(id)),
        ("type", Json::string("function")),
        (
            "function",
            object([
                ("name", Json::string(name)),
                ("arguments", Json::string(input.encode())),
            ]),
        ),
    ]))
}

fn tool_result(block: &Json) -> Result<Json, String> {
    let id = content::required(block, "tool_use_id")?;
    let mut result = match block.get("content") {
        Some(value) => content::content(value, false)?,
        None => Json::string(""),
    };
    if let Some(error) = block.get("is_error") {
        let Json::Bool(error) = error else {
            return Err("Anthropic tool_result is_error must be boolean".into());
        };
        if *error {
            result = Json::string(
                object([("is_error", Json::Bool(true)), ("content", result)]).encode(),
            );
        }
    }
    Ok(object([
        ("role", Json::string("tool")),
        ("tool_call_id", Json::string(id)),
        ("content", result),
    ]))
}
