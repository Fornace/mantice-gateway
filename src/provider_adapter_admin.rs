use crate::*;

mod probe;
mod prompt;
mod runs;
mod status;
mod validation;

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    runs::initialize(database)
}

pub(crate) fn handle(
    state: &Arc<AppState>,
    request: &HttpRequest,
    path: &str,
) -> Option<HttpResponse> {
    match (request.method.as_str(), path) {
        ("GET", "/admin/model-adapters") => Some(status::list(state)),
        ("POST", "/admin/model-adapters/rewrite") => Some(runs::start(state, &request.body)),
        (_, "/admin/model-adapters/rewrite") => {
            Some(HttpResponse::error(405, "method not allowed"))
        }
        _ => runs::handle(state, request, path),
    }
}

fn quick_error(status: u16, code: &str, message: &str) -> HttpResponse {
    HttpResponse::json(
        status,
        object([
            (
                "error",
                object([
                    ("code", Json::string(code)),
                    ("message", Json::string(message)),
                ]),
            ),
            (
                "quick_actions",
                Json::Array(vec![
                    object([
                        ("id", Json::string("add_provider")),
                        ("label", Json::string("Add provider")),
                    ]),
                    object([
                        ("id", Json::string("discover_models")),
                        ("label", Json::string("Discover models")),
                    ]),
                ]),
            ),
        ]),
    )
}

fn preserve_adapter() -> Json {
    object([
        ("version", Json::number(1)),
        (
            "request",
            object([("text_content", Json::string("preserve"))]),
        ),
        (
            "response",
            object([("text_content", Json::string("preserve"))]),
        ),
    ])
}

fn ask_flash(state: &Arc<AppState>, prompt: &str) -> Result<(String, Json), String> {
    let groups = flash_judge_groups(&state.routing.read().expect("routing lock"));
    for group in groups {
        let mut instruction = prompt.to_string();
        for _ in 0..3 {
            let body = object([
                ("model", Json::string(&group)),
                (
                    "messages",
                    Json::Array(vec![
                        object([
                            ("role", Json::string("system")),
                            (
                                "content",
                                Json::string(
                                    "Act as a compiler. Emit the requested JSON object immediately, with no analysis or Markdown.",
                                ),
                            ),
                        ]),
                        object([
                            ("role", Json::string("user")),
                            ("content", Json::string(&instruction)),
                        ]),
                    ]),
                ),
                ("max_tokens", Json::number(4_096)),
                ("temperature", Json::number(0.0)),
                ("reasoning_effort", Json::string("none")),
                (
                    "response_format",
                    object([("type", Json::string("json_object"))]),
                ),
            ]);
            let response = inference_entry::handle(
                state,
                HttpRequest {
                    method: "POST".to_string(),
                    path: "/v1/chat/completions".to_string(),
                    headers: HashMap::new(),
                    body: body.encode().into_bytes(),
                },
                "/v1/chat/completions",
                ApiPrincipal::Internal,
            );
            if !(200..300).contains(&response.status) {
                break;
            }
            let Ok(reply) = Json::parse(&response.body) else {
                break;
            };
            let content = probe::chat_text(&reply);
            let adapter = match Json::parse(content.trim().as_bytes()) {
                Ok(adapter) => adapter,
                Err(error) => {
                    instruction = prompt::repair_invalid(prompt, &content, &error);
                    continue;
                }
            };
            match provider_adapters::validate(&adapter) {
                Ok(()) => return Ok((group, adapter)),
                Err(error) => {
                    instruction = prompt::repair_invalid(prompt, &content, &error);
                }
            }
        }
    }
    Err("registered Flash models did not return valid adapter JSON".to_string())
}

fn generated_adapter(candidate: &Json, generator: &str, baselines: &[probe::Result]) -> Json {
    object([
        ("version", Json::number(2)),
        (
            "capabilities",
            candidate.get("capabilities").cloned().unwrap_or_else(|| {
                object([
                    ("buffered", Json::Bool(true)),
                    ("streaming", Json::Bool(true)),
                    ("tools", Json::Bool(true)),
                ])
            }),
        ),
        (
            "request",
            candidate.get("request").cloned().unwrap_or(Json::Null),
        ),
        (
            "response",
            candidate.get("response").cloned().unwrap_or(Json::Null),
        ),
        (
            "stream",
            candidate
                .get("stream")
                .cloned()
                .or_else(|| candidate.get("response").cloned())
                .unwrap_or(Json::Null),
        ),
        (
            "reason",
            Json::string(
                candidate
                    .get("reason")
                    .and_then(Json::as_str)
                    .unwrap_or("Flash-generated compatibility contract"),
            ),
        ),
        (
            "generated",
            object([
                ("by", Json::string(generator)),
                ("at", Json::number(unix_seconds())),
                (
                    "baseline_passed",
                    Json::Bool(baselines.iter().all(|result| result.passed)),
                ),
                ("validation_passed", Json::Bool(true)),
            ]),
        ),
    ])
}

fn failed_probe(kind: &str, error: String) -> probe::Result {
    probe::Result {
        passed: false,
        buffered_passed: false,
        status: 0,
        text: "transport or preparation failure".to_string(),
        wire_request: String::new(),
        raw: error,
        stream_passed: false,
        stream_status: 0,
        stream_text: String::new(),
        stream_raw: String::new(),
        api: "unresolved".to_string(),
        kind: kind.to_string(),
        tool_passed: false,
        tool_raw: String::new(),
    }
}

fn run_cases(
    state: &AppState,
    config: &ProviderConfig,
    model: &str,
    cases: &[(Json, bool, String)],
    adapter: &Arc<provider_adapters::CompiledAdapter>,
) -> Vec<probe::Result> {
    cases
        .iter()
        .map(|(params, vision, mode)| {
            probe::run(state, config, Some(params), model, *vision, mode, adapter).unwrap_or_else(
                |error| {
                    let kind = if *vision { "vision" } else { mode };
                    failed_probe(kind, error)
                },
            )
        })
        .collect()
}

fn rewrite_sync(state: &Arc<AppState>, body: &[u8]) -> HttpResponse {
    let value = match Json::parse(body) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(400, error),
    };
    let Some(provider_id) = value.get("provider_id").and_then(Json::as_str) else {
        return HttpResponse::error(400, "provider_id is required");
    };
    let Some(requested_model) = value.get("model").and_then(Json::as_str) else {
        return HttpResponse::error(400, "model is required");
    };
    let Some(model) = status::registered_model(state, provider_id, requested_model) else {
        return quick_error(
            404,
            "model_not_registered",
            "Register or discover this provider model first.",
        );
    };
    if model == "*" {
        return quick_error(
            409,
            "concrete_model_required",
            "Discover or route one concrete model or voice, then retry.",
        );
    }
    let routing = state.routing.read().expect("routing lock").clone();
    if flash_judge_groups(&routing).is_empty() {
        return quick_error(
            409,
            "flash_model_required",
            "Add one enabled public Flash/Fast chat model, then retry.",
        );
    }
    let Some(config) = routing
        .providers
        .iter()
        .find(|provider| provider.id == provider_id)
        .cloned()
    else {
        return HttpResponse::error(404, format!("provider {provider_id} not found"));
    };
    let mut seen = std::collections::BTreeSet::new();
    let cases = routing
        .deployments
        .iter()
        .filter(|deployment| {
            deployment.enabled
                && deployment.provider_id == provider_id
                && (deployment.upstream_model == model || deployment.upstream_model == "*")
        })
        .filter_map(|deployment| {
            let group = routing
                .model_groups
                .iter()
                .find(|group| group.enabled && group.name == deployment.model_group)?;
            let key = (
                group.mode.clone(),
                provider_probe_admin::is_vision_probe(&group.name, Some(deployment)),
            );
            seen.insert(key.clone())
                .then(|| (deployment.params.clone(), key.1, group.mode.clone()))
        })
        .collect::<Vec<_>>();
    if cases.is_empty() {
        return quick_error(
            409,
            "deployment_required",
            "Add this model to an enabled route, then retry.",
        );
    }
    let preserve = match provider_adapters::compile(Some(&preserve_adapter())) {
        Ok(adapter) => adapter,
        Err(error) => return quick_error(500, "standard_adapter_invalid", &error),
    };
    let baselines = run_cases(state, &config, &model, &cases, &preserve);
    let base_prompt = prompt::generator(&config, &model, &baselines);
    let mut generation_prompt = base_prompt.clone();
    let mut verified = None;
    let mut rejected = Vec::new();
    for _ in 0..3 {
        let (generator, candidate) = match ask_flash(state, &generation_prompt) {
            Ok(result) => result,
            Err(error) => return quick_error(502, "adapter_generation_failed", &error),
        };
        let compiled = match provider_adapters::compile(Some(&candidate)) {
            Ok(adapter) => adapter,
            Err(error) => return quick_error(422, "adapter_invalid", &error),
        };
        let validation = run_cases(state, &config, &model, &cases, &compiled);
        if validation::accepts(&compiled, &baselines, &validation).is_ok() {
            verified = Some((generator, candidate));
            break;
        }
        let capability_error = validation::accepts(&compiled, &baselines, &validation)
            .expect_err("failed adapter validation must explain why");
        rejected.push(object([
            ("candidate", candidate.clone()),
            ("validation", prompt::evidence(&validation)),
            ("capability_error", Json::string(&capability_error)),
        ]));
        generation_prompt =
            prompt::repair_validation(&base_prompt, &candidate, &validation, &capability_error);
    }
    let Some((generator, candidate)) = verified else {
        return HttpResponse::json(
            422,
            object([
                (
                    "error",
                    object([
                        ("code", Json::string("adapter_validation_failed")),
                        (
                            "message",
                            Json::string(
                                "Generated adapter failed its declared capability validation; nothing was saved.",
                            ),
                        ),
                    ]),
                ),
                ("baseline", prompt::evidence(&baselines)),
                ("rejected_attempts", Json::Array(rejected)),
            ]),
        );
    };
    let adapter = generated_adapter(&candidate, &generator, &baselines);
    let _update = state.routing_update.lock().expect("routing update lock");
    let mut current = state.routing.read().expect("routing lock").clone();
    let Some(provider) = current
        .providers
        .iter_mut()
        .find(|provider| provider.id == provider_id)
    else {
        return HttpResponse::error(409, "provider changed during adapter test");
    };
    provider.adapters.insert(model.clone(), adapter.clone());
    let revision = routing_revision(&current);
    if let Err(response) = persist_registry(state, &current) {
        return response;
    }
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("provider_id", Json::string(provider_id)),
            ("model", Json::string(model)),
            ("generator", Json::string(generator)),
            ("revision", Json::string(revision)),
            ("adapter", adapter),
        ]),
    )
}
