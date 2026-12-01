use super::*;

pub(super) enum IssueError {
    AlreadyUsed(String),
    IdempotencyMismatch,
    UserMissing,
    Collision,
    Database(String),
}

pub(super) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS token_issuance_keys(
           key_hash TEXT PRIMARY KEY,
           request_hash TEXT NOT NULL,
           token_hash TEXT NOT NULL,
           created_at INTEGER NOT NULL
         )",
    )?;
    let connection = database.connect()?;
    let has_request_hash = connection
        .prepare("SELECT request_hash FROM token_issuance_keys LIMIT 0")
        .is_ok();
    drop(connection);
    if !has_request_hash {
        database.exec(
            "ALTER TABLE token_issuance_keys
             ADD COLUMN request_hash TEXT NOT NULL DEFAULT ''",
        )?;
    }
    database.exec(
        "CREATE INDEX IF NOT EXISTS token_issuance_keys_created_idx
         ON token_issuance_keys(created_at)",
    )
}

pub(super) fn issue(
    database: &Database,
    key_hash: &str,
    request_hash: &str,
    token_hash: &str,
    quota: &TokenQuota,
) -> Result<(), IssueError> {
    let connection = database.connect().map_err(IssueError::Database)?;
    connection
        .exec("BEGIN IMMEDIATE")
        .map_err(IssueError::Database)?;
    let result = issue_in_transaction(&connection, key_hash, request_hash, token_hash, quota);
    match result {
        Ok(()) => connection.exec("COMMIT").map_err(IssueError::Database),
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}

/// The caller owns an immediate write transaction and must roll it back on error.
pub(super) fn issue_in_transaction(
    connection: &DbConnection,
    key_hash: &str,
    request_hash: &str,
    token_hash: &str,
    quota: &TokenQuota,
) -> Result<(), IssueError> {
    let mut key = connection
        .prepare("SELECT token_hash,request_hash FROM token_issuance_keys WHERE key_hash=?")
        .map_err(IssueError::Database)?;
    key.bind_text(1, key_hash).map_err(IssueError::Database)?;
    if key.step().map_err(IssueError::Database)? == SQLITE_ROW {
        return if key.text(1) == request_hash {
            Err(IssueError::AlreadyUsed(key.text(0)))
        } else {
            Err(IssueError::IdempotencyMismatch)
        };
    }
    let mut user = connection
        .prepare("SELECT 1 FROM users WHERE id=? AND deleted_at=0")
        .map_err(IssueError::Database)?;
    user.bind_text(1, &quota.user_id)
        .map_err(IssueError::Database)?;
    if user.step().map_err(IssueError::Database)? != SQLITE_ROW {
        return Err(IssueError::UserMissing);
    }
    let mut collision = connection
        .prepare("SELECT 1 FROM tokens WHERE token_hash=?")
        .map_err(IssueError::Database)?;
    collision
        .bind_text(1, token_hash)
        .map_err(IssueError::Database)?;
    if collision.step().map_err(IssueError::Database)? == SQLITE_ROW {
        return Err(IssueError::Collision);
    }
    insert_token(connection, token_hash, quota).map_err(IssueError::Database)?;
    let mut receipt = connection
        .prepare(
            "INSERT INTO token_issuance_keys(key_hash,request_hash,token_hash,created_at)
             VALUES(?,?,?,?)",
        )
        .map_err(IssueError::Database)?;
    receipt
        .bind_text(1, key_hash)
        .map_err(IssueError::Database)?;
    receipt
        .bind_text(2, request_hash)
        .map_err(IssueError::Database)?;
    receipt
        .bind_text(3, token_hash)
        .map_err(IssueError::Database)?;
    receipt
        .bind_i64(4, unix_seconds() as i64)
        .map_err(IssueError::Database)?;
    receipt.done().map_err(IssueError::Database)
}

fn insert_token(connection: &DbConnection, hash: &str, quota: &TokenQuota) -> Result<(), String> {
    let mut statement = connection.prepare(
        "INSERT INTO tokens(token_hash,user_id,label,allowed_models,request_limit,token_limit,requests_used,tokens_used,window_start,window_seconds,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,expires_at,enabled) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
    )?;
    statement.bind_text(1, hash)?;
    statement.bind_text(2, &quota.user_id)?;
    statement.bind_text(3, &quota.label)?;
    statement.bind_text(4, &allowed_models_json(&quota.allowed_models))?;
    statement.bind_i64(5, quota.request_limit as i64)?;
    statement.bind_i64(6, quota.token_limit as i64)?;
    statement.bind_i64(7, quota.requests_used as i64)?;
    statement.bind_i64(8, quota.tokens_used as i64)?;
    statement.bind_i64(9, quota.window_start as i64)?;
    statement.bind_i64(10, quota.window_seconds as i64)?;
    statement.bind_f64(11, quota.max_budget_usd)?;
    statement.bind_f64(12, quota.spend_usd)?;
    statement.bind_i64(13, quota.budget_window_seconds as i64)?;
    statement.bind_i64(14, quota.budget_reset_at as i64)?;
    statement.bind_i64(15, quota.expires_at as i64)?;
    statement.bind_i64(16, i64::from(quota.enabled))?;
    statement.done()
}
