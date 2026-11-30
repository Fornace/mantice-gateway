use crate::*;

mod chat;
mod modalities;
mod tools;

const SENTINEL: &str = "MANTICE_ADAPTER_PROBE_91D7";
pub(super) use chat::text as chat_text;

pub(super) struct Result {
    pub(super) passed: bool,
    pub(super) buffered_passed: bool,
    pub(super) status: u16,
    pub(super) text: String,
    pub(super) wire_request: String,
    pub(super) raw: String,
    pub(super) stream_passed: bool,
    pub(super) stream_status: u16,
    pub(super) stream_text: String,
    pub(super) stream_raw: String,
    pub(super) api: String,
    pub(super) kind: String,
    pub(super) tool_passed: bool,
    pub(super) tool_raw: String,
}

pub(super) fn request_body(
    state: &AppState,
    config: &ProviderConfig,
    params: Option<&Json>,
    model: &str,
    adapter: &provider_adapters::CompiledAdapter,
    body: Json,
) -> std::result::Result<(CurlResponse, String, String), String> {
    let mut effective = if let Some(params) = params {
        apply_deployment_params(ClientShape::OpenAiChat, &body, params)?
    } else {
        body
    };
    if let Some(params) = params {
        apply_route_reasoning(
            ClientShape::OpenAiChat,
            &mut effective,
            params,
            "",
            &config.id,
            model,
        );
        apply_model_card_defaults(ClientShape::OpenAiChat, &mut effective, params, model);
        strip_unsupported_sampling(&mut effective, params, model);
    }
    let mut prepared = prepare_request(
        config,
        ClientShape::OpenAiChat,
        model,
        &effective,
        false,
        None,
    )?;
    let api = provider_adapters::upstream_api(&prepared, ClientShape::OpenAiChat);
    if let Ok(mut wire_body) = Json::parse(&prepared.body)
        && provider_adapters::adapt_request(&mut wire_body, adapter, &api)
    {
        prepared.body = wire_body.encode().into_bytes();
    }
    provider_adapters::adapt_request_transport(&mut prepared, config, adapter, &api)?;
    prepared.adapter = Some(Arc::new(adapter.clone()));
    if let Some(params) = params {
        apply_deployment_headers(params, &mut prepared.headers);
    }
    let wire_request = String::from_utf8_lossy(&prepared.body)
        .chars()
        .take(8_000)
        .collect::<String>();
    match (plugin::TransportRequest {
        config,
        prepared: &prepared,
        model,
        timeout_ms: timeout_policy::bounded_ms(config.timeout_ms, 90_000),
        connect_timeout_ms: state.upstream_connect_timeout_ms,
        limits: state.upstream_http_limits,
    })
    .buffered()
    {
        Ok(response) => Ok((response, api, wire_request)),
        Err(error) => Err(format!(
            "wire API {api} failed with {error}; translated request was {}",
            Json::string(&wire_request).encode()
        )),
    }
}

fn request_chat(
    state: &AppState,
    config: &ProviderConfig,
    params: Option<&Json>,
    model: &str,
    adapter: &provider_adapters::CompiledAdapter,
    stream: bool,
    vision: bool,
) -> std::result::Result<(CurlResponse, String, String), String> {
    let mut body = chat::body(model, vision);
    if let Some(value) = body.get_mut("stream") {
        *value = Json::Bool(stream);
    }
    request_body(state, config, params, model, adapter, body)
}

fn run_chat(
    state: &AppState,
    config: &ProviderConfig,
    params: Option<&Json>,
    model: &str,
    adapter: &Arc<provider_adapters::CompiledAdapter>,
    vision: bool,
) -> std::result::Result<Result, String> {
    let (response, api, wire_request) =
        request_chat(state, config, params, model, adapter, false, vision)?;
    let raw = String::from_utf8_lossy(&response.body)
        .chars()
        .take(2_000)
        .collect();
    let text = Json::parse(&response.body)
        .ok()
        .map(|mut parsed| {
            if api != "openai-responses" {
                provider_adapters::adapt_response(&mut parsed, adapter, &api);
            }
            chat_text(&parsed)
        })
        .unwrap_or_default();
    let passed = (200..300).contains(&response.status) && text.trim() == SENTINEL;
    let (stream_response, stream_api, _) =
        request_chat(state, config, params, model, adapter, true, vision)?;
    let stream_raw = String::from_utf8_lossy(&stream_response.body)
        .chars()
        .take(6_000)
        .collect();
    let is_sse = stream_response.content_type.contains("text/event-stream");
    let stream_body = if is_sse {
        provider_adapters::adapt_sse_body(&stream_response.body, adapter.clone(), &stream_api)
    } else {
        stream_response.body.clone()
    };
    let stream_text = if is_sse {
        provider_adapters::sse_visible_text(&stream_body)
    } else {
        Json::parse(&stream_body)
            .ok()
            .as_ref()
            .map(chat_text)
            .unwrap_or_default()
    };
    let stream_passed =
        (200..300).contains(&stream_response.status) && stream_text.trim() == SENTINEL;
    let (tool_passed, tool_raw) = tools::run(state, config, params, model, adapter)
        .unwrap_or_else(|error| (false, format!("tool probe failed: {error}")));
    Ok(Result {
        passed: passed && stream_passed && tool_passed,
        buffered_passed: passed,
        status: response.status,
        text,
        wire_request,
        raw,
        stream_passed,
        stream_status: stream_response.status,
        stream_text,
        stream_raw,
        api,
        kind: if vision { "vision" } else { "chat" }.to_string(),
        tool_passed,
        tool_raw,
    })
}

fn modality_passed(shape: ClientShape, api: &str, value: &Json) -> bool {
    match shape {
        ClientShape::Embeddings => value
            .get("data")
            .and_then(Json::as_array)
            .and_then(|rows| rows.first())
            .and_then(|row| row.get("embedding"))
            .and_then(Json::as_array)
            .is_some_and(|embedding| !embedding.is_empty()),
        ClientShape::ImageGeneration => {
            let normalized = if api == "gemini-image" {
                gemini_images::openai_response(value).ok()
            } else {
                Some(value.clone())
            };
            normalized
                .as_ref()
                .and_then(|value| value.get("data"))
                .and_then(Json::as_array)
                .and_then(|rows| rows.first())
                .is_some_and(|row| {
                    row.get("b64_json")
                        .and_then(Json::as_str)
                        .or_else(|| row.get("url").and_then(Json::as_str))
                        .is_some_and(|data| data.len() > 32)
                })
        }
        ClientShape::VideoGeneration => value
            .get("id")
            .or_else(|| value.get("task_id"))
            .and_then(Json::as_str)
            .is_some_and(|id| !id.is_empty()),
        _ => false,
    }
}

fn run_modality(
    state: &AppState,
    config: &ProviderConfig,
    params: Option<&Json>,
    model: &str,
    mode: &str,
    adapter: &Arc<provider_adapters::CompiledAdapter>,
) -> std::result::Result<Result, String> {
    let (shape, body) = modalities::body(mode, model)?;
    let mut effective = if let Some(params) = params {
        apply_deployment_params(shape, &body, params)?
    } else {
        body
    };
    if let Some(params) = params {
        apply_route_reasoning(shape, &mut effective, params, "", &config.id, model);
        apply_model_card_defaults(shape, &mut effective, params, model);
        strip_unsupported_sampling(&mut effective, params, model);
    }
    let mut prepared = prepare_request(config, shape, model, &effective, false, None)?;
    let api = provider_adapters::upstream_api(&prepared, shape);
    if let Ok(mut wire_body) = Json::parse(&prepared.body)
        && provider_adapters::adapt_request(&mut wire_body, adapter, &api)
    {
        prepared.body = wire_body.encode().into_bytes();
    }
    provider_adapters::adapt_request_transport(&mut prepared, config, adapter, &api)?;
    prepared.adapter = Some(adapter.clone());
    if let Some(params) = params {
        apply_deployment_headers(params, &mut prepared.headers);
    }
    let wire_request = String::from_utf8_lossy(&prepared.body)
        .chars()
        .take(8_000)
        .collect::<String>();
    let response = (plugin::TransportRequest {
        config,
        prepared: &prepared,
        model,
        timeout_ms: timeout_policy::bounded_ms(config.timeout_ms, 120_000),
        connect_timeout_ms: state.upstream_connect_timeout_ms,
        limits: state.upstream_http_limits,
    })
    .buffered()
    .map_err(|error| error.to_string())?;
    if shape == ClientShape::AudioSpeech {
        let audio_type = response.content_type.starts_with("audio/")
            || response.content_type == "application/octet-stream";
        let passed =
            (200..300).contains(&response.status) && audio_type && response.body.len() > 32;
        let raw = if passed {
            format!(
                "<binary content-type={} bytes={}>",
                response.content_type,
                response.body.len()
            )
        } else {
            String::from_utf8_lossy(&response.body)
                .chars()
                .take(2_000)
                .collect()
        };
        return Ok(Result {
            passed,
            buffered_passed: passed,
            status: response.status,
            text: format!("audio payload: {} bytes", response.body.len()),
            wire_request,
            raw,
            stream_passed: passed,
            stream_status: response.status,
            stream_text: "binary audio response".into(),
            stream_raw: String::new(),
            api,
            kind: mode.to_string(),
            tool_passed: true,
            tool_raw: "not a chat API".into(),
        });
    }
    let raw = String::from_utf8_lossy(&response.body)
        .chars()
        .take(6_000)
        .collect::<String>();
    let parsed = Json::parse(&response.body).ok().map(|mut parsed| {
        provider_adapters::adapt_response(&mut parsed, adapter, &api);
        parsed
    });
    let passed = (200..300).contains(&response.status)
        && parsed
            .as_ref()
            .is_some_and(|parsed| modality_passed(shape, &api, parsed));
    Ok(Result {
        passed,
        buffered_passed: passed,
        status: response.status,
        text: if passed {
            "valid modality payload"
        } else {
            "invalid modality payload"
        }
        .into(),
        wire_request,
        raw,
        stream_passed: passed,
        stream_status: response.status,
        stream_text: "not streamed".into(),
        stream_raw: String::new(),
        api,
        kind: mode.to_string(),
        tool_passed: true,
        tool_raw: "not a chat API".into(),
    })
}

pub(super) fn run(
    state: &AppState,
    config: &ProviderConfig,
    params: Option<&Json>,
    model: &str,
    vision: bool,
    mode: &str,
    adapter: &Arc<provider_adapters::CompiledAdapter>,
) -> std::result::Result<Result, String> {
    if mode == "chat" {
        run_chat(state, config, params, model, adapter, vision)
    } else {
        run_modality(state, config, params, model, mode, adapter)
    }
}
