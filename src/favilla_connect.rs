mod store;

use std::collections::BTreeMap;

use crate::*;

pub(crate) use store::initialize;

const CLAIM_TTL_SECONDS: u64 = 600;
const CLAIM_PREFIX: &str = "mfc_";

pub(crate) fn is_control_token_authorized(request: &HttpRequest) -> bool {
    let Ok(expected) = std::env::var("MANTICE_CONTROL_TOKEN") else {
        return false;
    };
    let expected = expected.trim();
    if expected.len() < 16 {
        return false;
    }
    let Some(presented) = request
        .headers
        .get("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
        .map(str::trim)
    else {
        return false;
    };
    constant_time_eq(presented, expected)
}

pub(crate) fn handle_create_link(state: &AppState, request: &HttpRequest) -> HttpResponse {
    if request.body.len() > 8 * 1024 {
        return HttpResponse::error(413, "request body is too large");
    }
    let payload = if request.body.is_empty() {
        Json::Object(BTreeMap::new())
    } else {
        match Json::parse(&request.body) {
            Ok(value) => value,
            Err(error) => return HttpResponse::error(400, error),
        }
    };
    let label = store::clean_field(&payload, "label", 120).unwrap_or_else(|| "Favilla".into());
    let user_id = store::clean_field(&payload, "user_id", 80).unwrap_or_else(|| "favilla".into());
    let explicit_url = store::clean_field(&payload, "public_url", 512);
    let base_url = store::resolve_public_origin(request, explicit_url.as_deref());
    let secret = match secure_random::secret() {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(500, error),
    };
    let claim = format!("{CLAIM_PREFIX}{secret}");
    let claim_hash = sha256_hex(claim.as_bytes());
    let now = unix_seconds();
    let expires_at = now.saturating_add(CLAIM_TTL_SECONDS);

    if let Err(error) = store::save_claim(
        &state.db,
        &claim_hash,
        &label,
        &user_id,
        &base_url,
        now,
        expires_at,
    ) {
        return HttpResponse::error(500, error);
    }

    let enc_origin = store::percent_encode(&base_url);
    let enc_claim = store::percent_encode(&claim);
    let favilla_url = format!("favilla://connect?mantice={enc_origin}&claim={enc_claim}");
    let web_url =
        format!("https://www.fornace.app/favilla/connect?mantice={enc_origin}&claim={enc_claim}");
    store::no_store_json(
        201,
        object([
            ("ok", Json::Bool(true)),
            ("claim", Json::string(&claim)),
            ("base_url", Json::string(&base_url)),
            ("expires_at", Json::number(expires_at)),
            ("ttl_seconds", Json::number(CLAIM_TTL_SECONDS)),
            ("favilla_url", Json::string(&favilla_url)),
            ("web_url", Json::string(&web_url)),
        ]),
    )
}

pub(crate) fn handle_claim_preview(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let Some(claim) = store::query_param(&request.path, "claim") else {
        return HttpResponse::error(400, "claim parameter is required");
    };
    if !valid_claim(&claim) {
        return HttpResponse::error(404, "connect link is invalid or expired");
    }
    let Some((label, stored_base_url, expires_at)) = (match store::lookup_claim(&state.db, &claim) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(500, error),
    }) else {
        return HttpResponse::error(404, "connect link is invalid or expired");
    };
    let (routes_json, roles_json, route_count) = store::collect_routes_and_roles(state);
    let base_url = if stored_base_url.is_empty() {
        store::resolve_public_origin(request, None)
    } else {
        stored_base_url
    };
    store::no_store_json(
        200,
        object([
            ("valid", Json::Bool(true)),
            ("name", Json::string(store::instance_name())),
            ("label", Json::string(label)),
            ("base_url", Json::string(base_url)),
            ("expires_at", Json::number(expires_at)),
            ("route_count", Json::number(route_count as u64)),
            ("routes", routes_json),
            ("default_roles", roles_json),
        ]),
    )
}

pub(crate) fn handle_claim_redeem(state: &AppState, request: &HttpRequest) -> HttpResponse {
    if request.body.len() > 8 * 1024 {
        return HttpResponse::error(413, "request body is too large");
    }
    let payload = match Json::parse(&request.body) {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(400, error),
    };
    let Some(claim) = payload.get("claim").and_then(Json::as_str).map(str::trim) else {
        return HttpResponse::error(400, "claim is required");
    };
    if !valid_claim(claim) {
        return HttpResponse::error(404, "connect link is invalid or expired");
    }
    let device = store::clean_field(&payload, "device_name", 60);
    let claim_hash = sha256_hex(claim.as_bytes());
    let now = unix_seconds();
    let Some((label, user_id, stored_base_url)) =
        (match store::consume_claim(&state.db, &claim_hash, now) {
            Ok(value) => value,
            Err(error) => return HttpResponse::error(500, error),
        })
    else {
        return HttpResponse::error(404, "connect link is invalid or expired");
    };

    let _ = state.db.create_user(&user_id, "Favilla", "default");
    let token_label = match device {
        Some(name) => format!("{label} ({name})"),
        None => label,
    };
    let secret = match secure_random::secret() {
        Ok(value) => value,
        Err(error) => return HttpResponse::error(500, error),
    };
    let raw_token = format!("mantice_{secret}");
    let token_hash = sha256_hex(raw_token.as_bytes());
    let quota = TokenQuota {
        user_id,
        label: token_label,
        allowed_models: Vec::new(),
        request_limit: 0,
        token_limit: 0,
        requests_used: 0,
        tokens_used: 0,
        window_start: now,
        window_seconds: 2_592_000,
        max_budget_usd: 0.0,
        spend_usd: 0.0,
        budget_window_seconds: 0,
        budget_reset_at: 0,
        expires_at: 0,
        enabled: true,
    };
    let key_hash = sha256_hex(format!("favilla-claim:{claim_hash}").as_bytes());
    let req_hash = sha256_hex(format!("favilla-redeem:{claim_hash}:{token_hash}").as_bytes());
    if let Err(error) = token_issuance::issue(&state.db, &key_hash, &req_hash, &token_hash, &quota)
    {
        let msg = match error {
            token_issuance::IssueError::Database(m) => m,
            _ => "failed to issue Favilla API key".to_string(),
        };
        return HttpResponse::error(500, msg);
    }
    state
        .tokens
        .write()
        .expect("tokens lock")
        .insert(token_hash, quota);

    let (routes_json, roles_json, route_count) = store::collect_routes_and_roles(state);
    let origin = if stored_base_url.is_empty() {
        store::resolve_public_origin(request, None)
    } else {
        stored_base_url
    };
    let api_base = format!("{}/v1", origin.trim_end_matches('/'));
    store::no_store_json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("name", Json::string(store::instance_name())),
            ("base_url", Json::string(api_base)),
            ("origin", Json::string(origin)),
            ("api_key", Json::string(raw_token)),
            ("route_count", Json::number(route_count as u64)),
            ("routes", routes_json),
            ("default_roles", roles_json),
        ]),
    )
}

fn valid_claim(claim: &str) -> bool {
    claim.starts_with(CLAIM_PREFIX) && claim.len() >= 24 && claim.len() <= 200
}
