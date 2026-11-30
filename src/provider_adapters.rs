use std::sync::{Arc, OnceLock};

use crate::*;
pub(crate) mod catalogue;
mod gemini_reasoning;
pub(crate) use gemini_reasoning::with_gemini_reasoning;
mod capabilities;
pub(crate) use capabilities::{collapses_to_text, request_has_non_text_parts, request_uses_tools};
mod delimited;
mod multipart;
mod paths;
mod request_body;
pub(crate) use request_body::adapt_request_body;
mod rules;
mod sse;
mod transcript;
mod transport;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TextContentMode {
    Flatten,
    Preserve,
    /// Render the whole conversation into a single labelled user turn, for
    /// upstreams that only accept one. Lossy and opt-in: see `transcript`.
    Transcript,
}

#[derive(Clone, Debug)]
struct Program {
    text_content: TextContentMode,
    rules: Vec<rules::Rule>,
    multipart_fields: BTreeMap<String, String>,
    transport: BTreeMap<String, transport::Override>,
}

use capabilities::Capabilities;

#[derive(Clone, Debug)]
pub struct CompiledAdapter {
    pub(super) capabilities: Capabilities,
    request: Program,
    response: Program,
    stream: Program,
}

pub(crate) struct StreamAdapter {
    adapter: Arc<CompiledAdapter>,
    state: rules::StreamState,
}

fn implicit() -> Arc<CompiledAdapter> {
    static DEFAULT: OnceLock<Arc<CompiledAdapter>> = OnceLock::new();
    DEFAULT
        .get_or_init(|| {
            Arc::new(CompiledAdapter {
                capabilities: Capabilities::default(),
                request: Program {
                    text_content: TextContentMode::Flatten,
                    rules: Vec::new(),
                    multipart_fields: BTreeMap::new(),
                    transport: BTreeMap::new(),
                },
                response: Program {
                    text_content: TextContentMode::Flatten,
                    rules: Vec::new(),
                    multipart_fields: BTreeMap::new(),
                    transport: BTreeMap::new(),
                },
                stream: Program {
                    text_content: TextContentMode::Flatten,
                    rules: Vec::new(),
                    multipart_fields: BTreeMap::new(),
                    transport: BTreeMap::new(),
                },
            })
        })
        .clone()
}

pub fn standard() -> Arc<CompiledAdapter> {
    implicit()
}

pub fn for_prepared(prepared: &PreparedRequest) -> Arc<CompiledAdapter> {
    prepared.adapter.clone().unwrap_or_else(implicit)
}

fn mode(value: Option<&Json>, side: &str) -> Result<TextContentMode, String> {
    match value
        .and_then(|adapter| adapter.get(side))
        .and_then(|program| program.get("text_content"))
        .and_then(Json::as_str)
    {
        None | Some("flatten") => Ok(TextContentMode::Flatten),
        Some("preserve") => Ok(TextContentMode::Preserve),
        Some("transcript") => Ok(TextContentMode::Transcript),
        Some(_) => Err(format!(
            "adapter {side}.text_content must be flatten, preserve or transcript"
        )),
    }
}

fn multipart_fields(program: &Json) -> Result<BTreeMap<String, String>, String> {
    let valid = |field: &str| {
        !field.is_empty()
            && field.len() <= 128
            && field.bytes().all(|byte| {
                byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'[' | b']')
            })
    };
    program
        .get("multipart_fields")
        .and_then(Json::as_object)
        .map(|fields| {
            fields
                .iter()
                .map(|(from, value)| {
                    let to = value.as_str().filter(|field| valid(field)).ok_or_else(|| {
                        "adapter multipart field names must be strings".to_string()
                    })?;
                    if !valid(from) {
                        return Err("adapter multipart field names are bounded".to_string());
                    }
                    Ok((from.clone(), to.to_string()))
                })
                .collect()
        })
        .transpose()
        .map(|fields| fields.unwrap_or_default())
}

fn program(value: &Json, side: &str, fallback: Option<&Program>) -> Result<Program, String> {
    let Some(selected) = value.get(side) else {
        return fallback
            .cloned()
            .ok_or_else(|| format!("adapter {side} is required"));
    };
    let rules = selected
        .get("rules")
        .and_then(Json::as_array)
        .unwrap_or(&[]);
    if rules.len() > 128 {
        return Err(format!("adapter {side} has too many rules"));
    }
    Ok(Program {
        text_content: mode(Some(value), side)?,
        rules: rules
            .iter()
            .map(rules::compile)
            .collect::<Result<Vec<_>, _>>()?,
        multipart_fields: multipart_fields(selected)?,
        transport: transport::compile(selected)?,
    })
}

pub fn compile(value: Option<&Json>) -> Result<Arc<CompiledAdapter>, String> {
    let Some(value) = value else {
        return Ok(implicit());
    };
    if value.encode().len() > 64 * 1024 {
        return Err("adapter exceeds 64 KiB".to_string());
    }
    let version = value.get("version").and_then(Json::as_u64).unwrap_or(0);
    if !matches!(version, 1 | 2) {
        return Err("adapter version must be 1 or 2".to_string());
    }
    let request = program(value, "request", None)?;
    let response = program(value, "response", None)?;
    let stream = if version == 1 {
        response.clone()
    } else {
        program(value, "stream", Some(&response))?
    };
    Ok(Arc::new(CompiledAdapter {
        capabilities: capabilities::compile(value)?,
        request,
        response,
        stream,
    }))
}

pub(crate) fn validate(adapter: &Json) -> Result<(), String> {
    compile(Some(adapter)).map(|_| ())
}

pub(crate) fn text_part_str(value: &Json) -> Option<&str> {
    match value {
        Json::String(text) => Some(text),
        Json::Object(_) => {
            let kind = value.get("type").and_then(Json::as_str);
            if kind.is_some_and(|kind| !matches!(kind, "text" | "input_text" | "output_text")) {
                return None;
            }
            value
                .get("text")
                .and_then(Json::as_str)
                .or_else(|| value.get("content").and_then(Json::as_str))
        }
        _ => None,
    }
}

pub(crate) fn textual_content(value: &Json) -> Option<String> {
    match value {
        Json::String(text) => Some(text.clone()),
        Json::Array(parts) if !parts.is_empty() => {
            let mut output = String::new();
            for part in parts {
                output.push_str(text_part_str(part)?);
            }
            Some(output)
        }
        Json::Object(_) => text_part_str(value).map(str::to_string),
        _ => None,
    }
}

fn flatten_field(owner: &mut Json, field: &str) -> bool {
    let Some(content) = owner.get(field) else {
        return false;
    };
    if matches!(content, Json::String(_) | Json::Null) {
        return false;
    }
    let Some(text) = textual_content(content) else {
        return false;
    };
    let Some(slot) = owner.get_mut(field) else {
        return false;
    };
    *slot = Json::string(text);
    true
}

fn flatten_request(body: &mut Json) -> bool {
    let Some(Json::Array(messages)) = body.get_mut("messages") else {
        return false;
    };
    let mut changed = false;
    for message in messages {
        changed = flatten_field(message, "content") || changed;
    }
    changed
}

fn flatten_response(value: &mut Json) -> bool {
    let Some(Json::Array(choices)) = value.get_mut("choices") else {
        return false;
    };
    let mut changed = false;
    for choice in choices {
        for field in ["message", "delta"] {
            if let Some(owner) = choice.get_mut(field) {
                changed = flatten_field(owner, "content") || changed;
            }
        }
    }
    changed
}

fn client_api(shape: ClientShape) -> &'static str {
    match shape {
        ClientShape::OpenAiChat => "chat",
        ClientShape::OpenAiCompletion => "completions",
        ClientShape::OpenAiResponses => "responses",
        ClientShape::Anthropic => "anthropic",
        ClientShape::Embeddings => "embeddings",
        ClientShape::AudioSpeech => "speech",
        ClientShape::AudioTranscription => "transcription",
        ClientShape::ImageEdit => "image_edit",
        ClientShape::ImageGeneration => "image",
        ClientShape::VideoGeneration => "video",
        ClientShape::MediaTask => "media_task",
        ClientShape::SystemOne => "systemone",
    }
}

pub(crate) fn upstream_api(prepared: &PreparedRequest, shape: ClientShape) -> String {
    match prepared.provider_shape.as_str() {
        "openai" if prepared.legacy_completion_chat_adapter || !prepared.direct => {
            "openai-chat".to_string()
        }
        "openai" => format!("openai-{}", client_api(shape)),
        value => value.to_string(),
    }
}

pub(crate) fn adapt_request(body: &mut Json, adapter: &CompiledAdapter, api: &str) -> bool {
    // Anthropic and Bedrock Converse require native content-block arrays.
    // OpenAI text flattening would destroy their prepared wire schemas.
    if matches!(api, "anthropic" | "bedrock") {
        return rules::apply(&adapter.request.rules, body, api);
    }
    // Transcript implies flattening: parts are folded into text before the
    // conversation is rendered, so a collapsed turn never carries part arrays.
    let reshaped = match adapter.request.text_content {
        TextContentMode::Flatten => flatten_request(body),
        TextContentMode::Transcript => {
            let flattened = flatten_request(body);
            transcript::collapse(body) || flattened
        }
        TextContentMode::Preserve => false,
    };
    rules::apply(&adapter.request.rules, body, api) || reshaped
}

pub(crate) fn adapt_response(value: &mut Json, adapter: &CompiledAdapter, api: &str) -> bool {
    let flattened =
        adapter.response.text_content == TextContentMode::Flatten && flatten_response(value);
    rules::apply(&adapter.response.rules, value, api) || flattened
}

pub(crate) fn adapt_response_body(body: Vec<u8>, adapter: &CompiledAdapter, api: &str) -> Vec<u8> {
    let Ok(mut value) = Json::parse(&body) else {
        return body;
    };
    if !adapt_response(&mut value, adapter, api) {
        return body;
    }
    value.encode().into_bytes()
}

pub(crate) fn adapt_multipart_request(body: &mut Vec<u8>, adapter: &CompiledAdapter) -> bool {
    multipart::rewrite_fields(body, &adapter.request.multipart_fields)
}

pub(crate) fn adapt_request_transport(
    prepared: &mut PreparedRequest,
    config: &ProviderConfig,
    adapter: &CompiledAdapter,
    api: &str,
) -> Result<bool, String> {
    transport::apply(prepared, config, &adapter.request.transport, api)
}

pub fn adapt_sse_body(body: &[u8], adapter: Arc<CompiledAdapter>, api: &str) -> Vec<u8> {
    sse::adapt(body, adapter, api)
}

pub(crate) fn sse_visible_text(body: &[u8]) -> String {
    sse::visible_text(body)
}

impl StreamAdapter {
    pub(crate) fn new(adapter: Arc<CompiledAdapter>) -> Self {
        Self {
            adapter,
            state: rules::StreamState::default(),
        }
    }

    pub(crate) fn apply(&mut self, value: &mut Json, api: &str) -> rules::ApplyResult {
        let flattened =
            self.adapter.stream.text_content == TextContentMode::Flatten && flatten_response(value);
        let mut result =
            rules::apply_stream(&self.adapter.stream.rules, &mut self.state, value, api);
        result.changed |= flattened;
        result
    }
}

mod selection;
pub(crate) use selection::*;
