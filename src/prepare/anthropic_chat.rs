//! OpenAI chat -> Anthropic `/v1/messages` translation: lossless tools,
//! images and tool pairing, replacing the old text-only translation.
//! Conversion failures are request-shape errors; content is never dropped.

use crate::*;

mod output_format;
pub(crate) mod reasoning;
mod tool_schema;

#[cfg(test)]
mod tests;

/// Translate an OpenAI chat body into an Anthropic messages body. Every
/// message, tool and part is either translated or rejected: unknown shapes
/// fail loudly instead of being silently dropped upstream.
pub(crate) fn anthropic_chat_request(
    model: &str,
    body: &Json,
    max_tokens: u64,
) -> Result<Json, String> {
    let messages = body
        .get("messages")
        .and_then(Json::as_array)
        .ok_or("messages array is required")?;
    let mut system: Vec<String> = Vec::new();
    // Only the leading contiguous system/developer run hoists into the
    // top-level system field. Hoisting a later one would rewrite the shared
    // prefix on every turn (destroying Anthropic prompt-cache stability) and
    // reorder chronology, so later system/developer text stays in the flow
    // as a user-turn text block at its position.
    let mut leading_system = true;
    let mut out: Vec<Json> = Vec::new();
    // Tool pairing state: ids of the tool_use blocks in the assistant turn
    // that must be answered by the immediately following tool messages.
    let mut open_tool_uses: Vec<String> = Vec::new();
    let mut results: Vec<Json> = Vec::new();
    for message in messages {
        let role = message.get("role").and_then(Json::as_str).unwrap_or("user");
        if matches!(role, "tool" | "function") {
            leading_system = false;
            collect_tool_result(message, &open_tool_uses, &mut results)?;
            continue;
        }
        flush_results(&mut out, &mut open_tool_uses, &mut results)?;
        match role {
            "system" | "developer" => {
                let text = message_text(message)?;
                if leading_system {
                    system.push(text);
                } else if !text.is_empty() {
                    append_turn(&mut out, "user", vec![text_block(&text)]);
                }
            }
            "user" => {
                leading_system = false;
                let blocks = content_blocks(message.get("content"), true)?;
                append_turn(&mut out, "user", blocks);
            }
            "assistant" => {
                leading_system = false;
                let blocks = assistant_blocks(message, &mut open_tool_uses)?;
                append_turn(&mut out, "assistant", blocks);
            }
            other => return Err(format!("unsupported message role {other}")),
        }
    }
    flush_results(&mut out, &mut open_tool_uses, &mut results)?;
    if out.is_empty() {
        return Err("messages must contain at least one user or assistant turn".into());
    }
    let mut wire = Json::object();
    wire.insert("model".into(), Json::string(model));
    wire.insert("max_tokens".into(), Json::number(max_tokens));
    wire.insert("messages".into(), Json::Array(out));
    if !system.is_empty() {
        wire.insert(
            "system".into(),
            Json::Array(vec![text_block(&system.join("\n"))]),
        );
    }
    if let Some(tools) = translate_tools(body)? {
        wire.insert("tools".into(), tools);
    }
    if let Some(choice) = translate_tool_choice(body)? {
        wire.insert("tool_choice".into(), choice);
    }
    if let Some(stop) = body.get("stop") {
        let stops = stop.as_array().ok_or("stop must be an array of strings")?;
        if stops
            .iter()
            .any(|value| value.as_str().is_none_or(str::is_empty))
        {
            return Err("stop must contain nonempty strings".into());
        }
        wire.insert("stop_sequences".into(), stop.clone());
    }
    for key in ["temperature", "top_p"] {
        if let Some(value) = body.get(key) {
            wire.insert(key.into(), value.clone());
        }
    }
    reasoning::apply_controls(model, body, &mut wire)?;
    output_format::apply_format(body, &mut wire)?;
    let mut value = Json::Object(wire);
    apply_cache_breakpoints(&mut value, true);
    Ok(value)
}

/// Consecutive same-role turns merge (OpenAI allows them; the merged body
/// keeps one Anthropic message per role boundary).
fn append_turn(out: &mut Vec<Json>, role: &str, blocks: Vec<Json>) {
    if blocks.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.get("role").and_then(Json::as_str) == Some(role)
        && let Some(Json::Array(existing)) = last.get_mut("content")
    {
        existing.extend(blocks);
        return;
    }
    out.push(object([
        ("role", Json::string(role)),
        ("content", Json::Array(blocks)),
    ]));
}

fn text_block(text: &str) -> Json {
    object([("type", Json::string("text")), ("text", Json::string(text))])
}

fn message_text(message: &Json) -> Result<String, String> {
    match message.get("content") {
        None | Some(Json::Null) => Ok(String::new()),
        Some(Json::String(text)) => Ok(text.clone()),
        Some(Json::Array(_)) => {
            let blocks = content_blocks(message.get("content"), false)?;
            Ok(blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Json::as_str))
                .collect::<Vec<_>>()
                .join(""))
        }
        Some(_) => Err("unsupported system content shape".into()),
    }
}

/// OpenAI content (string or parts) -> Anthropic blocks. Unknown part types
/// are rejected, never dropped. Empty content yields no blocks.
fn content_blocks(content: Option<&Json>, images: bool) -> Result<Vec<Json>, String> {
    let Some(content) = content else {
        return Ok(Vec::new());
    };
    match content {
        Json::Null => Ok(Vec::new()),
        Json::String(text) => Ok(if text.is_empty() {
            Vec::new()
        } else {
            vec![text_block(text)]
        }),
        Json::Array(parts) => {
            let mut blocks = Vec::with_capacity(parts.len());
            for part in parts {
                match part.get("type").and_then(Json::as_str) {
                    Some("text") => blocks.push(text_block(
                        part.get("text")
                            .and_then(Json::as_str)
                            .ok_or("text part requires text")?,
                    )),
                    Some("image_url") if images => blocks.push(image_block(part)?),
                    Some(other) => return Err(format!("unsupported content part type {other}")),
                    None => return Err("content part requires a type".into()),
                }
            }
            Ok(blocks)
        }
        _ => Err("unsupported content shape".into()),
    }
}

fn image_block(part: &Json) -> Result<Json, String> {
    let url = part
        .get("image_url")
        .and_then(|value| value.get("url"))
        .and_then(Json::as_str)
        .ok_or("image_url part requires url")?;
    let source = if let Some(rest) = url.strip_prefix("data:") {
        let (media, data) = rest
            .split_once(";base64,")
            .ok_or("image data URL must be base64")?;
        if !matches!(
            media,
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        ) {
            return Err(format!("unsupported image media type {media}"));
        }
        if data.is_empty() {
            return Err("image data URL requires base64 data".into());
        }
        object([
            ("type", Json::string("base64")),
            ("media_type", Json::string(media)),
            ("data", Json::string(data)),
        ])
    } else if url.starts_with("https://") || url.starts_with("http://") {
        object([("type", Json::string("url")), ("url", Json::string(url))])
    } else {
        return Err("image_url must be an http(s) URL or data URL".into());
    };
    Ok(object([
        ("type", Json::string("image")),
        ("source", source),
    ]))
}

/// Assistant turn: optional text first, then one tool_use block per call.
/// `open_tool_uses` collects the ids the next tool messages must answer.
fn assistant_blocks(message: &Json, open_tool_uses: &mut Vec<String>) -> Result<Vec<Json>, String> {
    let mut blocks = content_blocks(message.get("content"), false)?;
    let Some(calls) = message.get("tool_calls").and_then(Json::as_array) else {
        return Ok(blocks);
    };
    for call in calls {
        let id = call
            .get("id")
            .and_then(Json::as_str)
            .filter(|id| !id.is_empty())
            .ok_or("tool_call requires a nonempty id")?;
        let function = call.get("function").ok_or("tool_call requires function")?;
        let name = function
            .get("name")
            .and_then(Json::as_str)
            .filter(|name| !name.is_empty())
            .ok_or("tool_call requires a function name")?;
        let arguments = function
            .get("arguments")
            .and_then(Json::as_str)
            .ok_or("tool_call arguments must be a JSON string")?;
        let input = Json::parse(arguments.as_bytes())
            .map_err(|error| format!("tool_call arguments are not valid JSON: {error}"))?;
        let Json::Object(_) = input else {
            return Err("tool_call arguments must encode a JSON object".into());
        };
        open_tool_uses.push(id.to_string());
        blocks.push(object([
            ("type", Json::string("tool_use")),
            ("id", Json::string(id)),
            ("name", Json::string(name)),
            ("input", input),
        ]));
    }
    Ok(blocks)
}

fn collect_tool_result(
    message: &Json,
    open_tool_uses: &[String],
    results: &mut Vec<Json>,
) -> Result<(), String> {
    if open_tool_uses.is_empty() {
        return Err("tool message has no preceding assistant tool_calls turn".into());
    }
    let id = message
        .get("tool_call_id")
        .and_then(Json::as_str)
        .filter(|id| !id.is_empty())
        .ok_or("tool message requires tool_call_id")?;
    if !open_tool_uses.contains(&id.to_string()) {
        return Err(format!(
            "tool result {id} matches no tool_call in the previous turn"
        ));
    }
    if results
        .iter()
        .any(|result| result.get("tool_use_id").and_then(Json::as_str) == Some(id))
    {
        return Err(format!("duplicate tool result for {id}"));
    }
    let content = match message.get("content") {
        None | Some(Json::Null) => Json::string(""),
        Some(Json::String(text)) => Json::string(text),
        Some(Json::Array(_)) => {
            let blocks = content_blocks(message.get("content"), false)?;
            Json::Array(blocks)
        }
        Some(_) => return Err("unsupported tool content shape".into()),
    };
    results.push(object([
        ("type", Json::string("tool_result")),
        ("tool_use_id", Json::string(id)),
        ("content", content),
    ]));
    Ok(())
}

/// Emit the collected tool results as ONE user turn immediately after the
/// assistant tool_use turn, validating the pairing in both directions.
fn flush_results(
    out: &mut Vec<Json>,
    open_tool_uses: &mut Vec<String>,
    results: &mut Vec<Json>,
) -> Result<(), String> {
    if open_tool_uses.is_empty() {
        if results.is_empty() {
            return Ok(());
        }
        return Err("tool result without a preceding assistant tool_calls turn".into());
    }
    if results.is_empty() {
        return Err(format!(
            "assistant tool_calls {} have no matching tool result in the following turn",
            open_tool_uses.join(", ")
        ));
    }
    for id in open_tool_uses.iter() {
        if !results
            .iter()
            .any(|result| result.get("tool_use_id").and_then(Json::as_str) == Some(id.as_str()))
        {
            return Err(format!("tool call {id} has no matching tool result"));
        }
    }
    append_turn(out, "user", std::mem::take(results));
    open_tool_uses.clear();
    Ok(())
}

fn translate_tools(body: &Json) -> Result<Option<Json>, String> {
    let Some(tools) = body.get("tools") else {
        return Ok(None);
    };
    let tools = tools
        .as_array()
        .ok_or("tools must be an array")?
        .iter()
        .map(|tool| {
            if tool.get("type").and_then(Json::as_str) != Some("function") {
                return Err("only function tools are supported".into());
            }
            let function = tool.get("function").ok_or("tool requires function")?;
            let name = function
                .get("name")
                .and_then(Json::as_str)
                .filter(|name| !name.is_empty())
                .ok_or("tool requires a name")?;
            let schema = tool_schema::input_schema(name, function.get("parameters"))?;
            let mut fields = vec![("name", Json::string(name)), ("input_schema", schema)];
            if let Some(description) = function.get("description") {
                fields.push(("description", description.clone()));
            }
            Ok(object(fields))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((!tools.is_empty()).then_some(Json::Array(tools)))
}

fn translate_tool_choice(body: &Json) -> Result<Option<Json>, String> {
    let Some(choice) = body.get("tool_choice") else {
        return Ok(None);
    };
    let translated = match choice {
        Json::String(kind) => match kind.as_str() {
            // Anthropic takes objects, never bare strings: auto/none map
            // directly, OpenAI "required" is Anthropic "any".
            "auto" => object([("type", Json::string("auto"))]),
            "none" => object([("type", Json::string("none"))]),
            "required" => object([("type", Json::string("any"))]),
            _ => return Err("unsupported tool_choice".into()),
        },
        Json::Object(_) => {
            if choice.get("type").and_then(Json::as_str) != Some("function") {
                return Err("only function tool_choice is supported".into());
            }
            let name = choice
                .get("function")
                .and_then(|function| function.get("name"))
                .or_else(|| choice.get("name"))
                .and_then(Json::as_str)
                .filter(|name| !name.is_empty())
                .ok_or("tool_choice requires a function name")?;
            object([("type", Json::string("tool")), ("name", Json::string(name))])
        }
        _ => return Err("unsupported tool_choice".into()),
    };
    Ok(Some(translated))
}
