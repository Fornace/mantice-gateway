use crate::*;
use std::collections::BTreeMap;

pub(super) fn gemini_chat_messages(body: &Json) -> Result<(Vec<Json>, Vec<Json>), String> {
    let messages = body
        .get("messages")
        .and_then(Json::as_array)
        .ok_or("messages array is required")?;
    let mut contents = Vec::new();
    let mut system_parts = Vec::new();
    let mut call_names = BTreeMap::new();
    for message in messages {
        let role = message.get("role").and_then(Json::as_str).unwrap_or("user");
        if matches!(role, "system" | "developer") {
            system_parts.extend(content_parts(
                message.get("content").unwrap_or(&Json::Null),
            )?);
            continue;
        }
        let mut parts = content_parts(message.get("content").unwrap_or(&Json::Null))?;
        if role == "assistant" {
            append_function_calls(message, &mut parts, &mut call_names)?;
        } else if role == "tool" {
            parts = vec![function_response(message, &call_names)?];
        }
        if !parts.is_empty() {
            contents.push(object([
                (
                    "role",
                    Json::string(if role == "assistant" { "model" } else { "user" }),
                ),
                ("parts", Json::Array(parts)),
            ]));
        }
    }
    Ok((contents, system_parts))
}

fn content_parts(content: &Json) -> Result<Vec<Json>, String> {
    match content {
        Json::Null => Ok(Vec::new()),
        Json::String(text) => Ok(vec![object([("text", Json::string(text))])]),
        Json::Array(values) => values.iter().map(content_part).collect(),
        _ => Err("Gemini message content must be text or an array".to_string()),
    }
}

fn content_part(part: &Json) -> Result<Json, String> {
    match part.get("type").and_then(Json::as_str) {
        Some("text" | "input_text" | "output_text") => part
            .get("text")
            .and_then(Json::as_str)
            .map(|text| object([("text", Json::string(text))]))
            .ok_or("Gemini text content part is missing text".to_string()),
        Some("image_url" | "input_image") => image_part(part),
        Some(other) => Err(format!("unsupported Gemini content part type: {other}")),
        None => part
            .get("text")
            .and_then(Json::as_str)
            .map(|text| object([("text", Json::string(text))]))
            .ok_or("Gemini content part is missing a supported type".to_string()),
    }
}

fn image_part(part: &Json) -> Result<Json, String> {
    let image = part
        .get("image_url")
        .or_else(|| part.get("url"))
        .ok_or("Gemini image content part is missing image_url")?;
    let url = image
        .as_str()
        .or_else(|| image.get("url").and_then(Json::as_str))
        .ok_or("Gemini image_url must contain a URL string")?;
    if let Some(data) = url.strip_prefix("data:") {
        let (metadata, payload) = data
            .split_once(',')
            .ok_or("Gemini image data URL is malformed")?;
        let mime = metadata
            .strip_suffix(";base64")
            .ok_or("Gemini image data URL must use base64")?;
        return Ok(object([(
            "inlineData",
            object([
                ("mimeType", Json::string(mime)),
                ("data", Json::string(payload)),
            ]),
        )]));
    }
    Ok(object([(
        "fileData",
        object([("fileUri", Json::string(url))]),
    )]))
}

fn append_function_calls(
    message: &Json,
    parts: &mut Vec<Json>,
    call_names: &mut BTreeMap<String, String>,
) -> Result<(), String> {
    let Some(calls) = message.get("tool_calls").and_then(Json::as_array) else {
        return Ok(());
    };
    let replay_signature = message
        .get("reasoning_details")
        .and_then(Json::as_array)
        .and_then(|details| {
            details.iter().find_map(|detail| {
                detail
                    .get("data")
                    .and_then(Json::as_str)
                    .or_else(|| detail.get("signature").and_then(Json::as_str))
            })
        });
    for (index, call) in calls.iter().enumerate() {
        let function = call
            .get("function")
            .ok_or("tool call is missing function")?;
        let name = function
            .get("name")
            .and_then(Json::as_str)
            .ok_or("tool call function is missing name")?;
        let args = match function.get("arguments") {
            Some(Json::String(value)) => Json::parse(value.as_bytes())?,
            Some(value) => value.clone(),
            None => Json::Object(Json::object()),
        };
        let id = call.get("id").and_then(Json::as_str);
        if let Some(id) = id {
            call_names.insert(id.to_string(), name.to_string());
        }
        let mut function_call = Json::object();
        function_call.insert("name".to_string(), Json::string(name));
        function_call.insert("args".to_string(), args);
        if let Some(id) = id {
            function_call.insert("id".to_string(), Json::string(id));
        }
        let mut wire_part = Json::object();
        wire_part.insert("functionCall".to_string(), Json::Object(function_call));
        if let Some(signature) = gemini_signatures::call_signature(call)?
            .or((index == 0).then_some(replay_signature).flatten())
        {
            wire_part.insert("thoughtSignature".to_string(), Json::string(signature));
        }
        parts.push(Json::Object(wire_part));
    }
    Ok(())
}

fn function_response(
    message: &Json,
    call_names: &BTreeMap<String, String>,
) -> Result<Json, String> {
    let id = message.get("tool_call_id").and_then(Json::as_str);
    let name = message
        .get("name")
        .and_then(Json::as_str)
        .or_else(|| id.and_then(|id| call_names.get(id).map(String::as_str)))
        .ok_or("tool result cannot be matched to a function name")?;
    let content = message.get("content").unwrap_or(&Json::Null);
    let response = object([(
        "output",
        match content {
            Json::Null => Json::string(""),
            value => value.clone(),
        },
    )]);
    let mut function = Json::object();
    function.insert("name".to_string(), Json::string(name));
    function.insert("response".to_string(), response);
    if let Some(id) = id {
        function.insert("id".to_string(), Json::string(id));
    }
    Ok(object([("functionResponse", Json::Object(function))]))
}

pub(super) fn gemini_tools(body: &Json) -> Result<Option<Json>, String> {
    let Some(tools) = body.get("tools").and_then(Json::as_array) else {
        return Ok(None);
    };
    let mut declarations = Vec::new();
    for tool in tools {
        if tool.get("type").and_then(Json::as_str) != Some("function") {
            return Err("Gemini chat supports function tools only".to_string());
        }
        let function = tool.get("function").unwrap_or(tool);
        let name = function
            .get("name")
            .and_then(Json::as_str)
            .ok_or("function tool is missing name")?;
        let mut declaration = Json::object();
        declaration.insert("name".to_string(), Json::string(name));
        if let Some(description) = function.get("description").and_then(Json::as_str) {
            declaration.insert("description".to_string(), Json::string(description));
        }
        declaration.insert(
            "parameters".to_string(),
            function
                .get("parameters")
                .map(super::gemini_schema::gemini_schema)
                .unwrap_or_else(|| Json::Object(Json::object())),
        );
        declarations.push(Json::Object(declaration));
    }
    Ok((!declarations.is_empty()).then(|| {
        Json::Array(vec![object([(
            "functionDeclarations",
            Json::Array(declarations),
        )])])
    }))
}

pub(super) fn gemini_tool_config(body: &Json) -> Result<Option<Json>, String> {
    let Some(choice) = body.get("tool_choice") else {
        return Ok(None);
    };
    let (mode, allowed) = match choice {
        Json::String(value) => match value.as_str() {
            "auto" => ("AUTO", None),
            "none" => ("NONE", None),
            "required" => ("ANY", None),
            _ => return Err(format!("unsupported Gemini tool_choice: {value}")),
        },
        Json::Object(_) => {
            let name = choice
                .get("function")
                .and_then(|function| function.get("name"))
                .and_then(Json::as_str)
                .ok_or("Gemini function tool_choice is missing a name")?;
            ("ANY", Some(name))
        }
        _ => return Err("Gemini tool_choice must be a string or function object".to_string()),
    };
    let mut config = Json::object();
    config.insert("mode".to_string(), Json::string(mode));
    if let Some(name) = allowed {
        config.insert(
            "allowedFunctionNames".to_string(),
            Json::Array(vec![Json::string(name)]),
        );
    }
    Ok(Some(object([(
        "functionCallingConfig",
        Json::Object(config),
    )])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_declarations_carry_only_gemini_schema_fields() {
        // Gemini rejects the whole request over one unknown schema field, so a
        // client literal spelled with `const` must never reach the wire.
        let body = Json::parse(
            br#"{"tools":[{"type":"function","function":{"name":"probe",
                "parameters":{"type":"object","additionalProperties":false,
                "properties":{"mode":{"anyOf":[{"const":"a"},{"const":"b"}]}}}}}]}"#,
        )
        .expect("body");
        let tools = gemini_tools(&body).expect("tools").expect("declarations");
        assert_eq!(
            tools.encode(),
            r#"[{"functionDeclarations":[{"name":"probe","parameters":{"properties":{"mode":{"anyOf":[{"enum":["a"],"type":"string"},{"enum":["b"],"type":"string"}]}},"type":"object"}}]}]"#
        );
    }

    #[test]
    fn replays_tool_signature_and_response_id() {
        let body = object([(
            "messages",
            Json::Array(vec![
                object([
                    ("role", Json::string("assistant")),
                    (
                        "reasoning_details",
                        Json::Array(vec![object([
                            ("type", Json::string("reasoning.encrypted")),
                            ("id", Json::string("signature-0")),
                            ("data", Json::string("opaque-signature")),
                        ])]),
                    ),
                    (
                        "tool_calls",
                        Json::Array(vec![object([
                            ("id", Json::string("call-1")),
                            ("type", Json::string("function")),
                            (
                                "function",
                                object([
                                    ("name", Json::string("lookup")),
                                    ("arguments", Json::string("{\"q\":\"pi\"}")),
                                ]),
                            ),
                        ])]),
                    ),
                ]),
                object([
                    ("role", Json::string("tool")),
                    ("tool_call_id", Json::string("call-1")),
                    ("name", Json::string("lookup")),
                    ("content", Json::string("{\"answer\":3.14}")),
                ]),
            ]),
        )]);
        let (contents, _) = gemini_chat_messages(&body).expect("messages");
        let function_call = contents[0]
            .get("parts")
            .and_then(Json::as_array)
            .and_then(|parts| parts.first())
            .expect("function call part");
        assert_eq!(
            function_call.get("thoughtSignature").and_then(Json::as_str),
            Some("opaque-signature")
        );
        assert_eq!(
            function_call
                .get("functionCall")
                .and_then(|call| call.get("id"))
                .and_then(Json::as_str),
            Some("call-1")
        );
        assert_eq!(
            contents[1]
                .get("parts")
                .and_then(Json::as_array)
                .and_then(|parts| parts.first())
                .and_then(|part| part.get("functionResponse"))
                .and_then(|response| response.get("id"))
                .and_then(Json::as_str),
            Some("call-1")
        );
    }
}
