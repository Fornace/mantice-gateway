use super::*;

fn resolve_token_hash(state: &AppState, fingerprint: &str) -> Result<String, HttpResponse> {
    let requested = fingerprint.to_ascii_lowercase();
    if !matches!(requested.len(), 12 | 64)
        || !requested
            .chars()
            .all(|character| character.is_ascii_hexdigit())
    {
        return Err(private_error(400, "invalid token fingerprint"));
    }
    let matches = state
        .tokens
        .read()
        .expect("tokens lock")
        .keys()
        .filter(|candidate| {
            if requested.len() == 64 {
                candidate.as_str() == requested
            } else {
                candidate.starts_with(&requested)
            }
        })
        .cloned()
        .collect::<Vec<_>>();
    match matches.as_slice() {
        [] => Err(private_error(404, "token not found")),
        [hash] => Ok(hash.clone()),
        _ => Err(private_error(409, "token fingerprint is ambiguous")),
    }
}

fn patch_string(value: &Json, key: &str, current: &str, limit: usize) -> Result<String, String> {
    let candidate = match value.get(key) {
        Some(value) => value
            .as_str()
            .ok_or_else(|| format!("{key} must be a string"))?,
        None => current,
    }
    .trim();
    if candidate.is_empty() || candidate.len() > limit || candidate.chars().any(char::is_control) {
        return Err(format!(
            "{key} must be 1 to {limit} characters without controls"
        ));
    }
    Ok(candidate.to_string())
}

fn patch_u64(value: &Json, key: &str, current: u64, allow_zero: bool) -> Result<u64, String> {
    let parsed = match value.get(key) {
        Some(value) => value
            .as_u64()
            .ok_or_else(|| format!("{key} must be a non-negative integer"))?,
        None => current,
    };
    if parsed > i64::MAX as u64 || (!allow_zero && parsed == 0) {
        return Err(format!("{key} is outside the supported range"));
    }
    Ok(parsed)
}

fn patch_bool(value: &Json, key: &str, current: bool) -> Result<bool, String> {
    match value.get(key) {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| format!("{key} must be a boolean")),
        None => Ok(current),
    }
}

fn patch_quota(current: &TokenQuota, value: &Json) -> Result<TokenQuota, String> {
    let fields = match value {
        Json::Object(fields) if !fields.is_empty() => fields,
        Json::Object(_) => return Err("at least one token field is required".to_string()),
        _ => return Err("token patch must be an object".to_string()),
    };
    let allowed = [
        "label",
        "allowed_models",
        "request_limit",
        "token_limit",
        "window_seconds",
        "max_budget_usd",
        "budget_window_seconds",
        "expires_at",
        "enabled",
        "reset_quota_window",
        "reset_budget_window",
    ];
    if let Some(field) = fields
        .keys()
        .find(|field| !allowed.contains(&field.as_str()))
    {
        return Err(format!("unknown or immutable token field {field}"));
    }
    let mut quota = current.clone();
    quota.label = patch_string(value, "label", &quota.label, 120)?;
    if value.get("allowed_models").is_some() {
        quota.allowed_models = allowed_models_from_value(value.get("allowed_models"))?;
        if quota.allowed_models.len() > 256
            || quota.allowed_models.iter().any(|model| {
                model.is_empty() || model.len() > 200 || model.chars().any(char::is_control)
            })
        {
            return Err(
                "allowed_models must contain at most 256 model names of 1 to 200 characters"
                    .to_string(),
            );
        }
    }
    quota.request_limit = patch_u64(value, "request_limit", quota.request_limit, true)?;
    quota.token_limit = patch_u64(value, "token_limit", quota.token_limit, true)?;
    let window = patch_u64(value, "window_seconds", quota.window_seconds, false)?;
    let reset_quota =
        patch_bool(value, "reset_quota_window", false)? || window != quota.window_seconds;
    quota.window_seconds = window;
    if reset_quota {
        quota.requests_used = 0;
        quota.tokens_used = 0;
        quota.window_start = unix_seconds();
    }
    quota.max_budget_usd = json_nonnegative_f64(value, &["max_budget_usd"], quota.max_budget_usd)?;
    let budget_window = patch_u64(
        value,
        "budget_window_seconds",
        quota.budget_window_seconds,
        true,
    )?;
    let reset_budget = patch_bool(value, "reset_budget_window", false)?
        || budget_window != quota.budget_window_seconds;
    quota.budget_window_seconds = budget_window;
    if reset_budget {
        quota.spend_usd = 0.0;
        quota.budget_reset_at = if budget_window == 0 {
            0
        } else {
            unix_seconds().saturating_add(budget_window)
        };
    }
    quota.expires_at = patch_u64(value, "expires_at", quota.expires_at, true)?;
    quota.enabled = patch_bool(value, "enabled", quota.enabled)?;
    Ok(quota)
}

fn persist_token(database: &Database, hash: &str, quota: &TokenQuota) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(
        "UPDATE tokens SET label=?,allowed_models=?,request_limit=?,token_limit=?,requests_used=?,tokens_used=?,window_start=?,window_seconds=?,max_budget_usd=?,spend_usd=?,budget_window_seconds=?,budget_reset_at=?,expires_at=?,enabled=? WHERE token_hash=? AND deleted_at=0",
    )?;
    statement.bind_text(1, &quota.label)?;
    statement.bind_text(2, &allowed_models_json(&quota.allowed_models))?;
    statement.bind_i64(3, quota.request_limit as i64)?;
    statement.bind_i64(4, quota.token_limit as i64)?;
    statement.bind_i64(5, quota.requests_used as i64)?;
    statement.bind_i64(6, quota.tokens_used as i64)?;
    statement.bind_i64(7, quota.window_start as i64)?;
    statement.bind_i64(8, quota.window_seconds as i64)?;
    statement.bind_f64(9, quota.max_budget_usd)?;
    statement.bind_f64(10, quota.spend_usd)?;
    statement.bind_i64(11, quota.budget_window_seconds as i64)?;
    statement.bind_i64(12, quota.budget_reset_at as i64)?;
    statement.bind_i64(13, quota.expires_at as i64)?;
    statement.bind_i64(14, i64::from(quota.enabled))?;
    statement.bind_text(15, hash)?;
    statement.done()
}

pub(crate) fn admin_update_token(state: &AppState, fingerprint: &str, body: &[u8]) -> HttpResponse {
    let hash = match resolve_token_hash(state, fingerprint) {
        Ok(hash) => hash,
        Err(response) => return response,
    };
    let value = match Json::parse(body) {
        Ok(value) => value,
        Err(error) => return private_error(400, error),
    };
    let current = state
        .tokens
        .read()
        .expect("tokens lock")
        .get(&hash)
        .cloned()
        .expect("resolved token remains present");
    let quota = match patch_quota(&current, &value) {
        Ok(quota) => quota,
        Err(error) => return private_error(400, error),
    };
    if let Err(error) = persist_token(&state.db, &hash, &quota) {
        return private_error(500, error);
    }
    state
        .tokens
        .write()
        .expect("tokens lock")
        .insert(hash.clone(), quota.clone());
    private_json(200, token_json(&hash, &quota))
}

pub(crate) fn admin_delete_token(state: &AppState, token_id: &str) -> HttpResponse {
    let hash = match resolve_token_hash(state, token_id) {
        Ok(hash) => hash,
        Err(response) => return response,
    };
    match state.db.delete_token(&hash) {
        Ok(true) => {
            state.tokens.write().expect("tokens lock").remove(&hash);
            private_json(
                200,
                object([
                    ("deleted", Json::Bool(true)),
                    ("fingerprint", Json::string(fingerprint(&hash))),
                ]),
            )
        }
        Ok(false) => private_error(404, "token not found"),
        Err(error) => private_error(500, error),
    }
}
