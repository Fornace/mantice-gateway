use crate::*;

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS favilla_connect_claims(
           claim_hash TEXT PRIMARY KEY,
           label TEXT NOT NULL,
           user_id TEXT NOT NULL,
           base_url TEXT NOT NULL DEFAULT '',
           created_at INTEGER NOT NULL,
           expires_at INTEGER NOT NULL,
           consumed_at INTEGER
         );
         CREATE INDEX IF NOT EXISTS favilla_connect_claims_exp_idx
         ON favilla_connect_claims(expires_at);",
    )
}

pub(super) fn save_claim(
    db: &Database,
    claim_hash: &str,
    label: &str,
    user_id: &str,
    base_url: &str,
    now: u64,
    expires_at: u64,
) -> Result<(), String> {
    let conn = db.connect()?;
    let mut prune = conn.prepare("DELETE FROM favilla_connect_claims WHERE expires_at<=?")?;
    prune.bind_i64(1, now as i64)?;
    prune.done()?;
    let mut ins = conn.prepare(
        "INSERT INTO favilla_connect_claims(claim_hash,label,user_id,base_url,created_at,expires_at,consumed_at)
         VALUES(?,?,?,?,?,?,NULL)",
    )?;
    ins.bind_text(1, claim_hash)?;
    ins.bind_text(2, label)?;
    ins.bind_text(3, user_id)?;
    ins.bind_text(4, base_url)?;
    ins.bind_i64(5, now as i64)?;
    ins.bind_i64(6, expires_at as i64)?;
    ins.done()
}

pub(super) fn lookup_claim(
    db: &Database,
    claim: &str,
) -> Result<Option<(String, String, u64)>, String> {
    let conn = db.connect()?;
    let mut stmt = conn.prepare(
        "SELECT label, base_url, expires_at FROM favilla_connect_claims
         WHERE claim_hash=? AND consumed_at IS NULL AND expires_at>?",
    )?;
    stmt.bind_text(1, &sha256_hex(claim.as_bytes()))?;
    stmt.bind_i64(2, unix_seconds() as i64)?;
    if stmt.step()? == SQLITE_ROW {
        Ok(Some((
            stmt.text(0),
            stmt.text(1),
            stmt.integer(2).max(0) as u64,
        )))
    } else {
        Ok(None)
    }
}

pub(super) struct Redemption {
    pub(super) base_url: String,
    pub(super) raw_token: String,
    pub(super) token_hash: String,
    pub(super) quota: TokenQuota,
}

pub(super) fn redeem_claim(
    db: &Database,
    claim_hash: &str,
    device: Option<&str>,
) -> Result<Option<Redemption>, String> {
    let conn = db.connect()?;
    // Serialize the validity check and all issuance writes, including claim consumption.
    conn.exec("BEGIN IMMEDIATE")?;
    let result = redeem_in_transaction(&conn, claim_hash, device).and_then(|redemption| {
        conn.exec("COMMIT")?;
        Ok(redemption)
    });
    if result.is_err() {
        let _ = conn.exec("ROLLBACK");
    }
    result
}

fn redeem_in_transaction(
    conn: &DbConnection,
    claim_hash: &str,
    device: Option<&str>,
) -> Result<Option<Redemption>, String> {
    let now = unix_seconds();
    let mut select = conn.prepare(
        "SELECT label, user_id, base_url FROM favilla_connect_claims
         WHERE claim_hash=? AND consumed_at IS NULL AND expires_at>?",
    )?;
    select.bind_text(1, claim_hash)?;
    select.bind_i64(2, now as i64)?;
    if select.step()? != SQLITE_ROW {
        return Ok(None);
    }
    let (label, user_id, base_url) = (select.text(0), select.text(1), select.text(2));
    drop(select);

    let raw_token = format!("mantice_{}", secure_random::secret()?);
    let token_hash = sha256_hex(raw_token.as_bytes());
    let mut user = conn.prepare(
        "INSERT INTO users(id,name,plan,group_id,created_at) VALUES(?,'Favilla','default','',?)
         ON CONFLICT(id) DO NOTHING",
    )?;
    user.bind_text(1, &user_id)?;
    user.bind_i64(2, now as i64)?;
    user.done()?;

    let quota = TokenQuota {
        user_id,
        label: match device {
            Some(name) => format!("{label} ({name})"),
            None => label,
        },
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
    token_issuance::issue_in_transaction(conn, &key_hash, &req_hash, &token_hash, &quota).map_err(
        |error| match error {
            token_issuance::IssueError::Database(message) => message,
            _ => "failed to issue Favilla API key".to_string(),
        },
    )?;

    let mut update = conn.prepare(
        "UPDATE favilla_connect_claims SET consumed_at=? WHERE claim_hash=? AND consumed_at IS NULL",
    )?;
    update.bind_i64(1, now as i64)?;
    update.bind_text(2, claim_hash)?;
    update.done()?;
    Ok(Some(Redemption {
        base_url,
        raw_token,
        token_hash,
        quota,
    }))
}

pub(super) fn collect_routes_and_roles(state: &AppState) -> (Json, Json, usize) {
    let routing = state.routing.read().expect("routing lock");
    let mut ids: Vec<String> = routing
        .model_groups
        .iter()
        .filter(|g| g.enabled && g.public && !g.name.ends_with("/*"))
        .map(|g| g.name.clone())
        .collect();
    ids.sort();
    let pick = |needles: &[&str]| -> Option<String> {
        needles
            .iter()
            .find_map(|n| ids.iter().find(|id| id.to_ascii_lowercase().contains(n)))
            .or_else(|| ids.first())
            .cloned()
    };
    let fast = pick(&["fast", "flash", "mini", "haiku", "nano", "lite"]);
    let deep = pick(&["deep", "max", "opus", "pro", "reason", "o3", "r1"]);
    let balanced = pick(&["balanced", "sonnet", "default", "chat", "gpt-5", "gpt-4"])
        .or_else(|| deep.clone())
        .or_else(|| fast.clone());
    let routes = Json::Array(
        ids.iter()
            .map(|id| object([("id", Json::string(id))]))
            .collect(),
    );
    let roles = object([
        ("fast", fast.map(Json::string).unwrap_or(Json::Null)),
        ("balanced", balanced.map(Json::string).unwrap_or(Json::Null)),
        ("deep", deep.map(Json::string).unwrap_or(Json::Null)),
    ]);
    (routes, roles, ids.len())
}

pub(super) fn no_store_json(status: u16, body: Json) -> HttpResponse {
    let mut response = HttpResponse::json(status, body);
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

pub(super) fn clean_field(payload: &Json, key: &str, max_len: usize) -> Option<String> {
    payload
        .get(key)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty() && v.len() <= max_len && !v.chars().any(char::is_control))
        .map(str::to_string)
}

pub(super) fn instance_name() -> String {
    std::env::var("MANTICE_INSTANCE_NAME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "Mantice".to_string())
}

pub(super) fn resolve_public_origin(request: &HttpRequest, explicit: Option<&str>) -> String {
    if let Some(url) = explicit {
        return url.trim_end_matches('/').to_string();
    }
    if let Ok(url) = std::env::var("MANTICE_PUBLIC_URL") {
        let trimmed = url.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let proto = request
        .headers
        .get("x-forwarded-proto")
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|v| matches!(*v, "http" | "https"))
        .unwrap_or("http");
    let host = request
        .headers
        .get("x-forwarded-host")
        .or_else(|| request.headers.get("host"))
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or("127.0.0.1:8080");
    format!("{proto}://{host}")
}

pub(super) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(super) fn query_param(path: &str, key: &str) -> Option<String> {
    let (_, query) = path.split_once('?')?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        if k == key {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(val) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
