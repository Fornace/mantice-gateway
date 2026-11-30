use crate::*;

mod payload;
use payload::probe_payload;
mod recovery;

pub(crate) fn is_vision_probe(group: &str, deployment: Option<&DeploymentConfig>) -> bool {
    plugin::active_plugin()
        .is_vision_probe_route(group)
        .unwrap_or_else(|| {
            group.to_ascii_lowercase().contains("vision")
                || deployment.is_some_and(deployment_vision)
        })
}

const CHAT_SENTINEL: &str = "MANTICE_PROVIDER_PROBE_6F2A";

pub(crate) fn handle(
    state: &Arc<AppState>,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    if path != "/admin/provider-probes/run" {
        return None;
    }
    Some(match request.method.as_str() {
        "POST" => run(state, &request.body),
        _ => HttpResponse::error(405, "method not allowed"),
    })
}

fn image_data(value: &Json) -> Option<(&'static str, usize)> {
    if let Ok(openai) = gemini_images::openai_response(value) {
        return image_data(&openai);
    }
    let item = value
        .get("data")
        .and_then(Json::as_array)
        .and_then(|rows| rows.first())?;
    if let Some(data) = item.get("b64_json").and_then(Json::as_str) {
        return Some(("b64_json", data.len()));
    }
    item.get("url")
        .and_then(Json::as_str)
        .map(|url| ("url", url.len()))
}

fn embedding_dimensions(value: &Json) -> Option<usize> {
    value
        .get("data")
        .and_then(Json::as_array)
        .and_then(|rows| rows.first())
        .and_then(|row| row.get("embedding"))
        .and_then(Json::as_array)
        .map(|values| values.len())
}

fn redact_large_data(value: &Json) -> Json {
    match value {
        Json::Array(values) => Json::Array(values.iter().map(redact_large_data).collect()),
        Json::Object(values) => Json::Object(
            values
                .iter()
                .map(|(key, value)| {
                    let redacted = if matches!(key.as_str(), "data" | "b64_json")
                        && value.as_str().is_some_and(|text| text.len() > 256)
                    {
                        Json::string(format!("<base64:{} chars>", value.as_str().unwrap().len()))
                    } else {
                        redact_large_data(value)
                    };
                    (key.clone(), redacted)
                })
                .collect(),
        ),
        value => value.clone(),
    }
}

fn observation(
    shape: ClientShape,
    vision: bool,
    parsed: &mut Json,
    adapter: &provider_adapters::CompiledAdapter,
    prepared: &PreparedRequest,
) -> (bool, Json) {
    if let Some(Ok(payload)) =
        plugin::active_plugin().response_payload(&prepared.provider_shape, parsed)
    {
        *parsed = payload;
    }
    let api = provider_adapters::upstream_api(prepared, shape);
    if prepared.provider_shape != "openai-responses" {
        provider_adapters::adapt_response(parsed, adapter, &api);
    }
    match shape {
        ClientShape::OpenAiChat => {
            let text = extract_response_text(&prepared.provider_shape, parsed);
            let semantic = if vision {
                text.to_ascii_lowercase().contains("red")
            } else {
                text.contains(CHAT_SENTINEL)
            };
            (
                semantic && !text.contains("[object Object]"),
                object([("text", Json::string(text))]),
            )
        }
        ClientShape::Embeddings => {
            let dimensions = embedding_dimensions(parsed).unwrap_or(0);
            (
                dimensions > 0,
                object([("dimensions", Json::number(dimensions))]),
            )
        }
        ClientShape::ImageGeneration => {
            let image = image_data(parsed);
            (
                image.is_some_and(|(_, length)| length > 32),
                object([
                    (
                        "format",
                        Json::string(image.map(|(format, _)| format).unwrap_or("missing")),
                    ),
                    (
                        "encoded_chars",
                        Json::number(image.map(|(_, length)| length).unwrap_or(0)),
                    ),
                ]),
            )
        }
        ClientShape::VideoGeneration => {
            let id = parsed.get("id").and_then(Json::as_str).unwrap_or("");
            (
                !id.is_empty(),
                object([
                    ("task_id", Json::string(id)),
                    (
                        "task_status",
                        Json::string(
                            parsed
                                .get("task_status")
                                .and_then(Json::as_str)
                                .unwrap_or("accepted"),
                        ),
                    ),
                ]),
            )
        }
        _ => (
            false,
            object([("detail", Json::string("unsupported probe shape"))]),
        ),
    }
}

pub fn run(state: &AppState, body: &[u8]) -> HttpResponse {
    let value = match Json::parse(body) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(400, error),
    };
    let Some(deployment_id) = value.get("deployment_id").and_then(Json::as_str) else {
        return HttpResponse::error(400, "deployment_id is required");
    };
    let routing = state.routing.read().expect("routing lock").clone();
    let Some(deployment) = routing
        .deployments
        .iter()
        .find(|deployment| deployment.id == deployment_id && deployment.enabled)
    else {
        return HttpResponse::error(404, "enabled deployment not found");
    };
    let Some(group) = routing
        .model_groups
        .iter()
        .find(|group| group.name == deployment.model_group && group.enabled)
    else {
        return HttpResponse::error(409, "enabled deployment group not found");
    };
    let Some(config) = routing
        .providers
        .iter()
        .find(|provider| provider.id == deployment.provider_id && provider.enabled)
    else {
        return HttpResponse::error(409, "enabled deployment provider not found");
    };
    if let Some(response) = plugin::active_plugin().custom_probe_provider(state, deployment) {
        return response;
    }
    let key = (config.id.clone(), deployment.upstream_model.clone());
    let generation = state
        .route_circuits
        .lock()
        .expect("route circuits lock")
        .get(&key)
        .map_or(0, |circuit| circuit.failures);
    let vision = is_vision_probe(&group.name, Some(deployment));
    let (shape, body) = probe_payload(&group.mode, vision, &deployment.upstream_model);
    let started = Instant::now();
    let result = (|| -> Result<(u16, Json, String), String> {
        let mut effective = apply_deployment_params(shape, &body, &deployment.params)?;
        if !matches!(shape, ClientShape::ImageGeneration | ClientShape::ImageEdit) {
            apply_route_reasoning(
                shape,
                &mut effective,
                &deployment.params,
                &deployment.model_group,
                &deployment.provider_id,
                &deployment.upstream_model,
            );
            apply_model_card_defaults(
                shape,
                &mut effective,
                &deployment.params,
                &deployment.upstream_model,
            );
            strip_unsupported_sampling(
                &mut effective,
                &deployment.params,
                &deployment.upstream_model,
            );
        }
        let mut prepared = prepare_request(
            config,
            shape,
            &deployment.upstream_model,
            &effective,
            false,
            None,
        )?;
        let adapter = provider_adapters::for_config(config, &deployment.upstream_model);
        let api = provider_adapters::upstream_api(&prepared, shape);
        if let Ok(mut wire_body) = Json::parse(&prepared.body)
            && provider_adapters::adapt_request(&mut wire_body, &adapter, &api)
        {
            prepared.body = wire_body.encode().into_bytes();
        }
        provider_adapters::adapt_request_transport(&mut prepared, config, &adapter, &api)?;
        apply_deployment_headers(&deployment.params, &mut prepared.headers);
        let response = (plugin::TransportRequest {
            config,
            prepared: &prepared,
            model: &deployment.upstream_model,
            timeout_ms: timeout_policy::bounded_ms(config.timeout_ms, 120_000),
            connect_timeout_ms: state.upstream_connect_timeout_ms,
            limits: state.upstream_http_limits,
        })
        .buffered()
        .map_err(|error| error.to_string())?;
        let sha = sha256_hex(&response.body);
        if shape == ClientShape::AudioSpeech {
            let audio_type = response.content_type.starts_with("audio/")
                || response.content_type == "application/octet-stream";
            let passed =
                (200..300).contains(&response.status) && audio_type && response.body.len() > 32;
            return Ok((
                response.status,
                object([
                    ("passed", Json::Bool(passed)),
                    (
                        "observation",
                        object([
                            ("encoded_bytes", Json::number(response.body.len())),
                            ("content_type", Json::string(response.content_type)),
                        ]),
                    ),
                    (
                        "raw_provider_response",
                        Json::string(format!("<binary:{} bytes>", response.body.len())),
                    ),
                ]),
                sha,
            ));
        }
        let parsed = Json::parse(&response.body).map_err(|error| {
            format!("invalid provider JSON (HTTP {}): {error}", response.status)
        })?;
        let raw = redact_large_data(&parsed).encode();
        let raw = raw.chars().take(6_000).collect::<String>();
        let mut adapted = parsed;
        let (semantic, detail) = observation(shape, vision, &mut adapted, &adapter, &prepared);
        let passed = (200..300).contains(&response.status) && semantic;
        Ok((
            response.status,
            object([
                ("passed", Json::Bool(passed)),
                ("observation", detail),
                ("raw_provider_response", Json::string(raw)),
            ]),
            sha,
        ))
    })();
    let latency = started.elapsed().as_millis() as u64;
    let (status, passed, detail, sha, error) = match result {
        Ok((status, detail, sha)) => (
            status,
            detail
                .get("passed")
                .and_then(Json::as_bool)
                .unwrap_or(false),
            detail,
            sha,
            String::new(),
        ),
        Err(error) => (0, false, Json::Null, String::new(), error),
    };
    let raw = detail
        .get("raw_provider_response")
        .and_then(Json::as_str)
        .unwrap_or(&error);
    recovery::settle(state, config, deployment, generation, status, passed, raw);
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(passed)),
            ("deployment_id", Json::string(&deployment.id)),
            ("provider_id", Json::string(&deployment.provider_id)),
            ("model_group", Json::string(&deployment.model_group)),
            ("mode", Json::string(&group.mode)),
            ("upstream_model", Json::string(&deployment.upstream_model)),
            ("http_status", Json::number(status)),
            ("latency_ms", Json::number(latency)),
            ("response_sha256", Json::string(sha)),
            ("detail", detail),
            ("error", Json::string(error)),
        ]),
    )
}
