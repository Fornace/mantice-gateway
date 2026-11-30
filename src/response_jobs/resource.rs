use super::*;
use std::collections::HashSet;

pub(crate) fn is_resource(path: &str) -> bool {
    path.starts_with("/v1/responses/") || path.starts_with("/responses/")
}

pub(crate) fn handle(
    state: &Arc<AppState>,
    request: &HttpRequest,
    principal: &ApiPrincipal,
    sink: &mut Option<ClientStreamSink<'_>>,
) -> HttpResponse {
    let (path, raw_query) = request.path.split_once('?').unwrap_or((&request.path, ""));
    let Some(resource) = path
        .strip_prefix("/v1/responses/")
        .or_else(|| path.strip_prefix("/responses/"))
    else {
        return unknown_route_error();
    };
    let cancel = resource.ends_with("/cancel");
    let id = if cancel {
        resource.strip_suffix("/cancel").unwrap_or(resource)
    } else {
        resource
    };
    if id.is_empty() || id.contains('/') || request.method != if cancel { "POST" } else { "GET" } {
        return unknown_route_error();
    }
    let key = match LocatorKey::load(&state.db) {
        Ok(key) => key,
        Err(_) => return HttpResponse::error(503, "Responses ownership storage is unavailable"),
    };
    let query = match Query::parse(raw_query, cancel) {
        Ok(query) => query,
        Err(error) => return HttpResponse::error(400, error),
    };
    if !request.body.is_empty() {
        return HttpResponse::error(
            400,
            "Responses retrieval/cancellation does not accept a body",
        );
    }
    let reference = if submission_handle::is_handle(id) {
        match submission_handle::resolve(&state.db, &key, id, principal) {
            Ok(reference) => reference,
            Err(response) => return response,
        }
    } else {
        let Some(binding) = key.decode(id, principal) else {
            return HttpResponse::error(404, "response not found");
        };
        context::Reference {
            binding,
            locator: id.into(),
        }
    };
    let binding = &reference.binding;
    match identity::retained(&state.db, binding, &reference.locator) {
        Ok(true) => {}
        Ok(false) => return HttpResponse::error(404, "response not found"),
        Err(_) => return HttpResponse::error(503, "Responses ownership storage is unavailable"),
    }
    if query.streaming && !binding.created_streaming {
        return HttpResponse::error(400, "response was not created with stream=true");
    }
    let target = match target::resolve(state, binding) {
        Ok(target) => target.resource(&binding.upstream_id, cancel, &query.encoded),
        Err(error) => return HttpResponse::error(503, error),
    };
    let model = binding.upstream_model.clone();
    let context = Context::for_retrieval(key, principal, reference, query.cursor);
    let outcome = super::request(
        state,
        &target.prepared,
        &target.config,
        &context,
        query.streaming,
        sink,
    );
    if let Err(upstream_http::Error::DeploymentInterrupted { upstream_started }) = &outcome.response
    {
        return error_contract::deployment::deliver(
            outcome.started,
            sink,
            ClientShape::OpenAiResponses,
            &model,
            *upstream_started,
        );
    }
    if outcome.started {
        return submission::already_written();
    }
    match outcome.response {
        Ok(response) if outcome.upstream_failed.is_none() => {
            let mut result =
                HttpResponse::text(response.status, &response.content_type, response.body);
            if let Some(value) = response.retry_after {
                result.headers.push(("Retry-After".into(), value));
            }
            result
        }
        _ => HttpResponse::error(
            502,
            "response retrieval interrupted; retry retrieval of the same response ID",
        ),
    }
}

struct Query {
    encoded: String,
    streaming: bool,
    cursor: Option<u64>,
}

impl Query {
    fn parse(raw: &str, cancel: bool) -> Result<Self, String> {
        let mut result = Self {
            encoded: String::new(),
            streaming: false,
            cursor: None,
        };
        if raw.is_empty() {
            return Ok(result);
        }
        if cancel || raw.len() > 8192 {
            return Err("invalid Responses resource query".into());
        }
        let mut seen = HashSet::new();
        let mut fields = Vec::new();
        for field in raw.split('&') {
            let (name, value) = field
                .split_once('=')
                .ok_or("query fields require a value")?;
            let name = form_decode(name).ok_or("invalid query encoding")?;
            let value = form_decode(value).ok_or("invalid query encoding")?;
            if name != "include[]" && !seen.insert(name.clone()) {
                return Err("duplicate Responses query field".into());
            }
            match name.as_str() {
                "stream" | "include_obfuscation" => {
                    let boolean = match value.as_str() {
                        "true" => true,
                        "false" => false,
                        _ => return Err("query boolean must be true or false".into()),
                    };
                    if name == "stream" {
                        result.streaming = boolean;
                    }
                }
                "starting_after" => {
                    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                        return Err("starting_after must be a nonnegative integer".into());
                    }
                    result.cursor = Some(
                        value
                            .parse()
                            .map_err(|_| "starting_after exceeds the supported range")?,
                    );
                }
                "include[]" => {
                    if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control)
                    {
                        return Err("invalid include field".into());
                    }
                }
                _ => return Err("unsupported Responses query field".into()),
            }
            fields.push(format!("{}={}", url_encode(&name), url_encode(&value)));
            if fields.len() > 64 {
                return Err("too many Responses query fields".into());
            }
        }
        if result.cursor.is_some() && !result.streaming {
            return Err("starting_after requires stream=true".into());
        }
        result.encoded = fields.join("&");
        Ok(result)
    }
}
