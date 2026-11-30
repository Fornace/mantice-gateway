use crate::{Database, DbConnection, SQLITE_ROW, TokenQuota, parse_allowed_models};

pub(crate) enum AdmissionError {
    Missing,
    Disabled,
    Budget,
    RequestLimit,
    TokenLimit,
    GroupBudget(String),
    GroupRequestLimit(String),
    Model,
    Database(String),
}

impl Database {
    /// Authentication preview only; no counters or quota windows are written.
    pub(crate) fn inspect_token(&self, hash: &str, now: u64) -> Result<TokenQuota, AdmissionError> {
        let connection = self.connect().map_err(AdmissionError::Database)?;
        evaluate(&connection, hash, now, false, None)
    }

    pub(crate) fn admit_token(&self, hash: &str, now: u64) -> Result<TokenQuota, AdmissionError> {
        let connection = self.connect().map_err(AdmissionError::Database)?;
        connection
            .exec("BEGIN IMMEDIATE")
            .map_err(AdmissionError::Database)?;
        let result = evaluate(&connection, hash, now, true, None);
        match result {
            Ok(quota) => {
                connection
                    .exec("COMMIT")
                    .map_err(AdmissionError::Database)?;
                Ok(quota)
            }
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
}

/// The caller owns the transaction; quota and ownership storage commit together.
pub(crate) fn admit_in_transaction(
    connection: &DbConnection,
    hash: &str,
    now: u64,
    model: &str,
) -> Result<TokenQuota, AdmissionError> {
    evaluate(connection, hash, now, true, Some(model))
}

fn evaluate(
    connection: &DbConnection,
    hash: &str,
    now: u64,
    charge: bool,
    model: Option<&str>,
) -> Result<TokenQuota, AdmissionError> {
    let mut quota = load_token(connection, hash)?.ok_or(AdmissionError::Missing)?;
    if !quota.enabled || (quota.expires_at != 0 && now >= quota.expires_at) {
        return Err(AdmissionError::Disabled);
    }
    if now.saturating_sub(quota.window_start) >= quota.window_seconds {
        quota.window_start = now;
        quota.requests_used = 0;
        quota.tokens_used = 0;
    }
    if quota.budget_window_seconds != 0
        && (quota.budget_reset_at == 0 || now >= quota.budget_reset_at)
    {
        quota.spend_usd = 0.0;
        quota.budget_reset_at = now.saturating_add(quota.budget_window_seconds);
    }
    if quota.max_budget_usd != 0.0 && quota.spend_usd >= quota.max_budget_usd {
        return Err(AdmissionError::Budget);
    }
    if quota.request_limit != 0 && quota.requests_used >= quota.request_limit {
        return Err(AdmissionError::RequestLimit);
    }
    if quota.token_limit != 0 && quota.tokens_used >= quota.token_limit {
        return Err(AdmissionError::TokenLimit);
    }
    check_model(&quota.allowed_models, model)?;
    check_group(connection, &quota.user_id, now, charge, model)?;
    if charge {
        quota.requests_used = next_request(quota.requests_used)?;
        persist(connection, hash, &quota)?;
    }
    Ok(quota)
}

fn load_token(connection: &DbConnection, hash: &str) -> Result<Option<TokenQuota>, AdmissionError> {
    let mut statement = connection
        .prepare(
            "SELECT user_id,label,allowed_models,request_limit,token_limit,requests_used,tokens_used,window_start,window_seconds,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,expires_at,enabled FROM tokens WHERE token_hash=? AND deleted_at=0",
        )
        .map_err(AdmissionError::Database)?;
    statement
        .bind_text(1, hash)
        .map_err(AdmissionError::Database)?;
    if statement.step().map_err(AdmissionError::Database)? != SQLITE_ROW {
        return Ok(None);
    }
    Ok(Some(TokenQuota {
        user_id: statement.text(0),
        label: statement.text(1),
        allowed_models: parse_allowed_models(&statement.text(2))
            .map_err(AdmissionError::Database)?,
        request_limit: statement.integer(3).max(0) as u64,
        token_limit: statement.integer(4).max(0) as u64,
        requests_used: statement.integer(5).max(0) as u64,
        tokens_used: statement.integer(6).max(0) as u64,
        window_start: statement.integer(7).max(0) as u64,
        window_seconds: statement.integer(8).max(1) as u64,
        max_budget_usd: statement.double(9).max(0.0),
        spend_usd: statement.double(10).max(0.0),
        budget_window_seconds: statement.integer(11).max(0) as u64,
        budget_reset_at: statement.integer(12).max(0) as u64,
        expires_at: statement.integer(13).max(0) as u64,
        enabled: statement.integer(14) != 0,
    }))
}

fn check_group(
    connection: &DbConnection,
    user_id: &str,
    now: u64,
    charge: bool,
    model: Option<&str>,
) -> Result<(), AdmissionError> {
    let mut user = connection
        .prepare("SELECT group_id FROM users WHERE id=? AND deleted_at=0")
        .map_err(AdmissionError::Database)?;
    user.bind_text(1, user_id)
        .map_err(AdmissionError::Database)?;
    if user.step().map_err(AdmissionError::Database)? != SQLITE_ROW {
        return Err(AdmissionError::Database(format!(
            "active token references missing user {user_id}"
        )));
    }
    let group_id = user.text(0);
    if group_id.is_empty() {
        return Ok(());
    }
    let mut group = connection
        .prepare(
            "SELECT max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,request_limit,requests_used,allowed_models FROM groups WHERE id=?",
        )
        .map_err(AdmissionError::Database)?;
    group
        .bind_text(1, &group_id)
        .map_err(AdmissionError::Database)?;
    if group.step().map_err(AdmissionError::Database)? != SQLITE_ROW {
        return Err(AdmissionError::Database(format!(
            "user {user_id} references missing group {group_id}"
        )));
    }
    let budget = group.double(0).max(0.0);
    let mut spend = group.double(1).max(0.0);
    let window = group.integer(2).max(0) as u64;
    let mut reset_at = group.integer(3).max(0) as u64;
    let limit = group.integer(4).max(0) as u64;
    let mut used = group.integer(5).max(0) as u64;
    check_model(
        &parse_allowed_models(&group.text(6)).map_err(AdmissionError::Database)?,
        model,
    )?;
    if window != 0 && (reset_at == 0 || now >= reset_at) {
        spend = 0.0;
        used = 0;
        reset_at = now.saturating_add(window);
    }
    if budget > 0.0 && spend >= budget {
        return Err(AdmissionError::GroupBudget(group_id));
    }
    if limit > 0 && used >= limit {
        return Err(AdmissionError::GroupRequestLimit(group_id));
    }
    if !charge {
        return Ok(());
    }
    let mut update = connection
        .prepare("UPDATE groups SET spend_usd=?,requests_used=?,budget_reset_at=? WHERE id=?")
        .map_err(AdmissionError::Database)?;
    update
        .bind_f64(1, spend)
        .map_err(AdmissionError::Database)?;
    update
        .bind_i64(2, next_request(used)? as i64)
        .map_err(AdmissionError::Database)?;
    update
        .bind_i64(3, reset_at as i64)
        .map_err(AdmissionError::Database)?;
    update
        .bind_text(4, &group_id)
        .map_err(AdmissionError::Database)?;
    update.done().map_err(AdmissionError::Database)?;
    changed_one(connection)
}

fn check_model(allowed: &[String], model: Option<&str>) -> Result<(), AdmissionError> {
    if model.is_some_and(|model| !allowed.is_empty() && !allowed.iter().any(|item| item == model)) {
        Err(AdmissionError::Model)
    } else {
        Ok(())
    }
}

fn persist(
    connection: &DbConnection,
    hash: &str,
    quota: &TokenQuota,
) -> Result<(), AdmissionError> {
    let mut statement = connection
        .prepare(
            "UPDATE tokens SET requests_used=?,tokens_used=?,window_start=?,spend_usd=?,budget_reset_at=? WHERE token_hash=?",
        )
        .map_err(AdmissionError::Database)?;
    statement
        .bind_i64(1, quota.requests_used as i64)
        .and_then(|_| statement.bind_i64(2, quota.tokens_used as i64))
        .and_then(|_| statement.bind_i64(3, quota.window_start as i64))
        .and_then(|_| statement.bind_f64(4, quota.spend_usd))
        .and_then(|_| statement.bind_i64(5, quota.budget_reset_at as i64))
        .and_then(|_| statement.bind_text(6, hash))
        .and_then(|_| statement.done())
        .map_err(AdmissionError::Database)?;
    changed_one(connection)
}

fn next_request(value: u64) -> Result<u64, AdmissionError> {
    value
        .checked_add(1)
        .filter(|next| *next <= i64::MAX as u64)
        .ok_or_else(|| AdmissionError::Database("request counter overflow".into()))
}

fn changed_one(connection: &DbConnection) -> Result<(), AdmissionError> {
    let mut query = connection
        .prepare("SELECT changes()")
        .map_err(AdmissionError::Database)?;
    if query.step().map_err(AdmissionError::Database)? != SQLITE_ROW || query.integer(0) != 1 {
        return Err(AdmissionError::Database(
            "quota update did not persist".into(),
        ));
    }
    Ok(())
}
