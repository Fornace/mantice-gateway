//! Report gateway charges and uncertainty without changing request execution.
use crate::*;

pub(crate) const PROTOCOL: &str = "mantice-cost-v1";

pub(crate) fn ceiling(deployment: &DeploymentConfig, model: &str) -> Option<f64> {
    let rates = [
        deployment.input_cost_per_token,
        deployment.cached_input_cost_per_token,
        deployment.output_cost_per_token,
    ];
    if rates.iter().any(|price| !price.is_finite() || *price < 0.0) {
        return None;
    }
    if rates.iter().all(|price| *price == 0.0) {
        return Some(0.0);
    }
    let card = effective_model_card(&deployment.params, model);
    let input = if rates[0].max(rates[1]) > 0.0 {
        let default = card_limit(&card, "max_input_tokens")?;
        // The advertised call ceiling covers explicit long-context opt-ins too.
        // Default context metadata remains unchanged; this is a billing bound.
        default.max(systemone::input_limit(&deployment.params, true).unwrap_or(default)) as f64
    } else {
        0.0
    };
    let output = if rates[2] > 0.0 {
        card_limit(&card, "max_output_tokens")? as f64
    } else {
        0.0
    };
    // Reserve the complete declared model window, including reasoning output.
    // A rounded-up bound never understates the six-decimal ledger charge.
    Some(((input * rates[0].max(rates[1]) + output * rates[2]) * 1e6).ceil() / 1e6)
}

pub(crate) fn required(body: Option<&Json>) -> bool {
    body.and_then(|value| value.get("require_metering"))
        .and_then(Json::as_bool)
        == Some(true)
}

pub(crate) fn catalog(routing: &RoutingRegistry, group: &str) -> Json {
    let mut groups = BTreeSet::from([group.to_string()]);
    let mut pending = vec![group.to_string()];
    while let Some(group) = pending.pop() {
        if let Some(fallbacks) = routing.fallbacks.get(&group) {
            for fallback in fallbacks {
                if groups.insert(fallback.clone()) {
                    pending.push(fallback.clone());
                }
            }
        }
    }
    let mut maximum: Option<f64> = None;
    let routes = routing
        .deployments
        .iter()
        .filter(|deployment| deployment.enabled && groups.contains(&deployment.model_group))
        .map(|deployment| {
            let bound = ceiling(deployment, &deployment.upstream_model);
            if let Some(bound) = bound {
                maximum = Some(maximum.unwrap_or(0.0).max(bound));
            }
            let mut fields = vec![
                ("deployment_id", Json::string(&deployment.id)),
                ("group", Json::string(&deployment.model_group)),
                ("upstream_model", Json::string(&deployment.upstream_model)),
                (
                    "call_cost_ceiling_usd",
                    bound.map(Json::number).unwrap_or(Json::Null),
                ),
            ];
            if systemone::input_limit(&deployment.params, true).is_some() {
                let mut default = deployment.clone();
                if let Json::Object(params) = &mut default.params {
                    params.remove("systemone");
                }
                fields.push((
                    "default_call_cost_ceiling_usd",
                    ceiling(&default, &default.upstream_model)
                        .map(Json::number)
                        .unwrap_or(Json::Null),
                ));
            }
            object(fields)
        })
        .collect();
    object([
        ("protocol", Json::string(PROTOCOL)),
        (
            "call_cost_ceiling_usd",
            maximum.map(Json::number).unwrap_or(Json::Null),
        ),
        ("routes", Json::Array(routes)),
    ])
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn receipt(
    request_id: &str,
    candidate: &Candidate,
    model: &str,
    usage: NormalizedUsage,
    cost: f64,
    upstream_usage: bool,
    settled: bool,
) -> Json {
    object([
        ("protocol", Json::string(PROTOCOL)),
        ("request_id", Json::string(request_id)),
        (
            "deployment_id",
            Json::string(&candidate.deployment.config.id),
        ),
        (
            "provider_id",
            Json::string(&candidate.deployment.config.provider_id),
        ),
        ("group", Json::string(&candidate.group)),
        ("upstream_model", Json::string(model)),
        ("cost_usd", Json::number(cost)),
        ("settled", Json::Bool(settled)),
        (
            "usage_basis",
            Json::string(if upstream_usage {
                "upstream"
            } else {
                "estimated"
            }),
        ),
        ("input_tokens", Json::number(usage.input_tokens)),
        (
            "cached_input_tokens",
            Json::number(usage.cached_input_tokens),
        ),
        ("output_tokens", Json::number(usage.output_tokens)),
    ])
}

/// Only call from paths that have not dispatched the requested inference.
pub(crate) fn rejected_before_dispatch(
    state: &Arc<AppState>,
    request: &HttpRequest,
    mut response: HttpResponse,
) -> HttpResponse {
    if response.status >= 400 && required(Json::parse(&request.body).ok().as_ref()) {
        not_submitted(&mut response, &state.live_events.request_id());
    }
    response
}

pub(crate) fn not_submitted(response: &mut HttpResponse, request_id: &str) {
    attach(
        response,
        object([
            ("protocol", Json::string(PROTOCOL)),
            ("request_id", Json::string(request_id)),
            ("settled", Json::Bool(true)),
            ("cost_usd", Json::number(0)),
            ("usage_basis", Json::string("not_submitted")),
            ("deployment_id", Json::Null),
            ("provider_id", Json::Null),
            ("group", Json::Null),
            ("upstream_model", Json::Null),
            ("input_tokens", Json::number(0)),
            ("output_tokens", Json::number(0)),
            ("cached_input_tokens", Json::number(0)),
        ]),
        false,
    );
}

pub(crate) fn attach(response: &mut HttpResponse, receipt: Json, include_body: bool) {
    response
        .headers
        .retain(|(name, _)| !name.eq_ignore_ascii_case("X-Mantice-Metering"));
    let body = if include_body {
        match Json::parse(&response.body) {
            Ok(Json::Object(fields)) => Some(fields),
            _ => None,
        }
    } else {
        None
    };
    let header = if body.is_some()
        && let Json::Object(mut fields) = receipt.clone()
    {
        if let Some(Json::Array(attempts)) = fields.remove("attempt_reports") {
            fields.insert("attempt_reports_count".into(), Json::number(attempts.len()));
            fields.insert("attempt_reports_in_body".into(), Json::Bool(true));
        }
        Json::Object(fields)
    } else {
        receipt.clone()
    };
    response
        .headers
        .push(("X-Mantice-Metering".to_string(), header.encode()));
    if let Some(mut fields) = body {
        fields.insert("mantice".to_string(), receipt);
        response.body = Json::Object(fields).encode().into_bytes();
    }
}
