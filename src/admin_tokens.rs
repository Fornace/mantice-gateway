use super::*;
use token_issuance::IssueError;

mod tokens;
mod users;

pub(super) use tokens::{admin_delete_token, admin_update_token};
pub(super) use users::{admin_delete_user, admin_update_user};

pub(super) fn initialize(database: &Database) -> Result<(), String> {
    token_issuance::initialize(database)
}

impl Database {
    fn user_exists(&self, id: &str) -> Result<bool, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare("SELECT 1 FROM users WHERE id=?")?;
        statement.bind_text(1, id)?;
        Ok(statement.step()? == SQLITE_ROW)
    }

    fn active_user_exists(&self, id: &str) -> Result<bool, String> {
        let connection = self.connect()?;
        let mut statement =
            connection.prepare("SELECT 1 FROM users WHERE id=? AND deleted_at=0")?;
        statement.bind_text(1, id)?;
        Ok(statement.step()? == SQLITE_ROW)
    }

    fn group_exists(&self, id: &str) -> Result<bool, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare("SELECT 1 FROM groups WHERE id=?")?;
        statement.bind_text(1, id)?;
        Ok(statement.step()? == SQLITE_ROW)
    }
}

pub(super) fn admin_create_user(state: &AppState, body: &[u8]) -> HttpResponse {
    let value = match Json::parse(body) {
        Ok(value) => value,
        Err(error) => return private_error(400, error),
    };
    let id = match value.get("id").and_then(Json::as_str) {
        Some(value) if valid_identifier(value) => value.to_string(),
        Some(_) => return private_error(400, "invalid user id"),
        None => match secure_random::secret() {
            Ok(secret) => format!("usr_{}", &secret[..20]),
            Err(error) => return private_error(503, error),
        },
    };
    let name = value
        .get("name")
        .and_then(Json::as_str)
        .unwrap_or("")
        .trim();
    if name.is_empty() || name.chars().count() > 100 {
        return private_error(400, "name must be 1 to 100 characters");
    }
    let plan = value
        .get("plan")
        .and_then(Json::as_str)
        .unwrap_or("default");
    if !valid_identifier(plan) {
        return private_error(400, "invalid plan");
    }
    match state.db.user_exists(&id) {
        Ok(true) => return private_error(409, format!("user {id} already exists")),
        Ok(false) => {}
        Err(error) => return private_error(500, error),
    }
    let group_id = value.get("group_id").and_then(Json::as_str);
    if let Some(gid) = group_id {
        if !valid_identifier(gid) {
            return private_error(400, "invalid group_id");
        }
        match state.db.group_exists(gid) {
            Ok(true) => {}
            Ok(false) => return private_error(400, format!("group {gid} does not exist")),
            Err(error) => return private_error(500, error),
        }
    }
    if let Err(error) = state.db.create_user_with_group(&id, name, plan, group_id) {
        return match state.db.user_exists(&id) {
            Ok(true) => private_error(409, format!("user {id} already exists")),
            _ => private_error(500, error),
        };
    }
    private_json(
        201,
        object([
            ("id", Json::string(id)),
            ("name", Json::string(name)),
            ("plan", Json::string(plan)),
            (
                "group_id",
                match group_id {
                    Some(gid) => Json::string(gid),
                    None => Json::Null,
                },
            ),
        ]),
    )
}

pub(super) fn admin_create_token(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let idempotency_key = match request.headers.get("idempotency-key") {
        Some(key)
            if (16..=200).contains(&key.len())
                && key.bytes().all(|byte| (b'!'..=b'~').contains(&byte)) =>
        {
            key
        }
        _ => {
            return private_error(400, "Idempotency-Key must be 16 to 200 visible ASCII bytes");
        }
    };
    let value = match Json::parse(&request.body) {
        Ok(value) => value,
        Err(error) => return private_error(400, error),
    };
    let user_id = match value.get("user_id").and_then(Json::as_str) {
        Some(value) if valid_identifier(value) => value.to_string(),
        _ => return private_error(400, "valid user_id is required"),
    };
    let quota = match quota_from_json(&value, &user_id) {
        Ok(quota) => quota,
        Err(error) => return private_error(400, error),
    };
    let key_hash = sha256_hex(idempotency_key.as_bytes());
    let request_hash = sha256_hex(&request.body);
    for _ in 0..3 {
        let token = match secure_random::secret() {
            Ok(secret) => format!("mantice_{secret}"),
            Err(error) => return private_error(503, error),
        };
        let token_hash = sha256_hex(token.as_bytes());
        match token_issuance::issue(&state.db, &key_hash, &request_hash, &token_hash, &quota) {
            Ok(()) => {
                state
                    .tokens
                    .write()
                    .expect("tokens lock")
                    .insert(token_hash.clone(), quota.clone());
                let mut body = token_json(&token_hash, &quota)
                    .as_object()
                    .cloned()
                    .expect("token response object");
                body.insert("token".to_string(), Json::string(token));
                return private_json(201, Json::Object(body));
            }
            Err(IssueError::Collision) => continue,
            Err(IssueError::AlreadyUsed(existing_hash)) => {
                return private_json(
                    409,
                    object([
                        (
                            "error",
                            Json::string("Idempotency-Key was already consumed"),
                        ),
                        ("fingerprint", Json::string(fingerprint(&existing_hash))),
                        ("can_disable", Json::Bool(true)),
                    ]),
                );
            }
            Err(IssueError::IdempotencyMismatch) => {
                return private_error(409, "Idempotency-Key belongs to a different request");
            }
            Err(IssueError::UserMissing) => {
                return private_error(400, format!("user {user_id} does not exist"));
            }
            Err(IssueError::Database(error)) => return private_error(500, error),
        }
    }
    private_error(503, "secure token collision budget exhausted")
}

pub(super) fn admin_list_tokens(state: &AppState) -> HttpResponse {
    let snapshot = match state.db.load_tokens() {
        Ok(tokens) => tokens,
        Err(error) => return private_error(500, error),
    };
    *state.tokens.write().expect("tokens lock") = snapshot.clone();
    let mut tokens = snapshot
        .iter()
        .map(|(hash, quota)| token_json(hash, quota))
        .collect::<Vec<_>>();
    tokens.sort_by(|left, right| {
        left.get("label")
            .and_then(Json::as_str)
            .cmp(&right.get("label").and_then(Json::as_str))
    });
    private_json(200, object([("data", Json::Array(tokens))]))
}

fn quota_from_json(value: &Json, user_id: &str) -> Result<TokenQuota, String> {
    let allowed_models = allowed_models_from_value(value.get("allowed_models"))?;
    if allowed_models.len() > 256
        || allowed_models.iter().any(|model| {
            model.is_empty() || model.len() > 200 || model.chars().any(char::is_control)
        })
    {
        return Err(
            "allowed_models must contain at most 256 model names of 1 to 200 characters"
                .to_string(),
        );
    }
    let label = value
        .get("label")
        .and_then(Json::as_str)
        .unwrap_or("default");
    if label.is_empty() || label.len() > 120 || label.chars().any(char::is_control) {
        return Err("label must be 1 to 120 characters without controls".to_string());
    }
    let max_budget_usd = json_nonnegative_f64(value, &["max_budget_usd"], 0.0)?;
    let now = unix_seconds();
    let request_limit = persisted_u64(value, "request_limit", 0, true)?;
    let token_limit = persisted_u64(value, "token_limit", 0, true)?;
    let window_seconds = persisted_u64(value, "window_seconds", 2_592_000, false)?;
    let budget_window_seconds = persisted_u64(value, "budget_window_seconds", 0, true)?;
    if budget_window_seconds > (i64::MAX as u64).saturating_sub(now) {
        return Err("budget_window_seconds is too large".to_string());
    }
    let expires_at = persisted_u64(value, "expires_at", 0, true)?;
    Ok(TokenQuota {
        user_id: user_id.to_string(),
        label: label.to_string(),
        allowed_models,
        request_limit,
        token_limit,
        requests_used: 0,
        tokens_used: 0,
        window_start: now,
        window_seconds,
        max_budget_usd,
        spend_usd: 0.0,
        budget_window_seconds,
        budget_reset_at: if budget_window_seconds == 0 {
            0
        } else {
            now.saturating_add(budget_window_seconds)
        },
        expires_at,
        enabled: value.get("enabled").and_then(Json::as_bool).unwrap_or(true),
    })
}

fn persisted_u64(value: &Json, key: &str, default: u64, allow_zero: bool) -> Result<u64, String> {
    let parsed = value.get(key).and_then(Json::as_u64).unwrap_or(default);
    if parsed > i64::MAX as u64 || (!allow_zero && parsed == 0) {
        return Err(format!("{key} is outside the supported range"));
    }
    Ok(parsed)
}

fn token_json(hash: &str, quota: &TokenQuota) -> Json {
    object([
        ("fingerprint", Json::string(fingerprint(hash))),
        ("user_id", Json::string(&quota.user_id)),
        ("label", Json::string(&quota.label)),
        (
            "allowed_models",
            Json::Array(quota.allowed_models.iter().map(Json::string).collect()),
        ),
        ("request_limit", Json::number(quota.request_limit)),
        ("token_limit", Json::number(quota.token_limit)),
        ("requests_used", Json::number(quota.requests_used)),
        ("tokens_used", Json::number(quota.tokens_used)),
        ("window_start", Json::number(quota.window_start)),
        ("window_seconds", Json::number(quota.window_seconds)),
        ("max_budget_usd", Json::number(quota.max_budget_usd)),
        ("spend_usd", Json::number(quota.spend_usd)),
        (
            "budget_window_seconds",
            Json::number(quota.budget_window_seconds),
        ),
        ("budget_reset_at", Json::number(quota.budget_reset_at)),
        ("expires_at", Json::number(quota.expires_at)),
        ("enabled", Json::Bool(quota.enabled)),
    ])
}

fn fingerprint(hash: &str) -> String {
    hash.chars().take(12).collect()
}

pub(super) fn valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 120
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

pub(super) fn private_json(status: u16, body: Json) -> HttpResponse {
    let mut response = HttpResponse::json(status, body);
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store, private".to_string()));
    response
        .headers
        .push(("Pragma".to_string(), "no-cache".to_string()));
    response
}

pub(super) fn private_error(status: u16, message: impl Into<String>) -> HttpResponse {
    let mut response = HttpResponse::error(status, message.into());
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store, private".to_string()));
    response
        .headers
        .push(("Pragma".to_string(), "no-cache".to_string()));
    response
}
