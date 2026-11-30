use super::*;

pub(super) fn initialize(db: &Database) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec(
        "PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS response_job_accounts(
           job_id TEXT PRIMARY KEY, metadata TEXT NOT NULL,
           locator TEXT NOT NULL DEFAULT '', upstream_id TEXT NOT NULL DEFAULT '',
           state TEXT NOT NULL DEFAULT 'prepared', terminal_state TEXT NOT NULL DEFAULT '',
           settled INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL,
           updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS response_jobs_pending
           ON response_job_accounts(settled,updated_at);
         CREATE INDEX IF NOT EXISTS response_jobs_resource
           ON response_job_accounts(upstream_id);
         CREATE INDEX IF NOT EXISTS response_jobs_receipts
           ON response_job_accounts(state,updated_at);",
    )?;
    admission::initialize(db)
}

/// Freeze attribution before sending any provider request. No prompt, output,
/// provider credential, or plaintext API token is retained in this ledger.
pub(super) fn reserve(
    state: &AppState,
    principal: &ApiPrincipal,
    candidate: &Candidate,
    original: &Json,
) -> Result<String, PreparationError> {
    let mut quota = quota::Request::new(principal)?;
    let id = reserve_inner(state, principal, candidate, original, &mut quota)?
        .ok_or(PreparationError::Capacity)?;
    quota.committed(state);
    Ok(id)
}

fn reserve_inner(
    state: &AppState,
    principal: &ApiPrincipal,
    candidate: &Candidate,
    original: &Json,
    quota: &mut quota::Request<'_>,
) -> Result<Option<String>, quota::ReservationError> {
    let connection = state.db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let count = admission::count(&connection)?;
    if count >= admission::maximum() {
        return Ok(None);
    }
    let token_hash = principal.token_hash().unwrap_or("");
    let mut group = connection.prepare(
        "SELECT COALESCE(u.group_id,'') FROM tokens t JOIN users u ON u.id=t.user_id WHERE t.token_hash=?",
    )?;
    group.bind_text(1, token_hash)?;
    let billing_group = if group.step()? == SQLITE_ROW {
        group.text(0)
    } else {
        String::new()
    };
    drop(group);
    let config = &candidate.deployment.config;
    for price in [
        config.input_cost_per_token,
        config.cached_input_cost_per_token,
        config.output_cost_per_token,
    ] {
        if !price.is_finite() || price < 0.0 {
            return Err("invalid Responses accounting price".into());
        }
    }
    let metadata = object([
        ("token_hash", Json::string(token_hash)),
        ("billing_group", Json::string(billing_group)),
        ("route_group", Json::string(&candidate.group)),
        ("provider_id", Json::string(&config.provider_id)),
        ("deployment_id", Json::string(&config.id)),
        (
            "model",
            Json::string(
                original
                    .get("model")
                    .and_then(Json::as_str)
                    .unwrap_or(&candidate.group),
            ),
        ),
        ("input_price", Json::number(config.input_cost_per_token)),
        (
            "cached_input_price",
            Json::number(config.cached_input_cost_per_token),
        ),
        ("output_price", Json::number(config.output_cost_per_token)),
    ]);
    let metadata = metadata.encode();
    if metadata.len() > 16_384 {
        return Err("Responses accounting metadata exceeds storage allowance".into());
    }
    let id = secure_random::secret()?;
    let mut insert = connection.prepare(
        "INSERT INTO response_job_accounts(job_id,metadata,created_at,updated_at) VALUES(?,?,?,?)",
    )?;
    insert.bind_text(1, &id)?;
    insert.bind_text(2, &metadata)?;
    insert.bind_i64(3, unix_seconds() as i64)?;
    insert.bind_i64(4, unix_seconds() as i64)?;
    insert.done()?;
    drop(insert);
    charges::changed_one(&connection)?;
    if admission::count(&connection)? != count + 1 {
        return Err("Responses inventory reservation did not persist".into());
    }
    quota.admit(
        &connection,
        original
            .get("model")
            .and_then(Json::as_str)
            .unwrap_or(&candidate.group),
    )?;
    connection.exec("COMMIT")?;
    Ok(Some(id))
}

pub(super) fn observe(
    db: &Database,
    reference: &context::Reference,
    resource: &Json,
    lease: Option<&str>,
) -> Result<Option<settlement::Settled>, String> {
    let key = LocatorKey::load(db)?;
    if !resource_index::refresh(db, &key, Some(&reference.binding.upstream_id))? {
        return Err("retained Responses identity migration pending".into());
    }
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let canonical = identity::find(&connection, &key, &reference.binding)?
        .ok_or("Responses resource has no retained owner")?;
    if canonical.binding.job_id != reference.binding.job_id
        || canonical.locator != reference.locator
    {
        return Err("Responses accounting reference is not the canonical owner".into());
    }
    if let Some(token) = lease
        && !poll_queue::owns(&connection, token)?
    {
        return Err("Responses recovery lease expired".into());
    }
    let result = observe_in_transaction(&connection, reference, resource);
    match result {
        Ok(value) => {
            connection.exec("COMMIT")?;
            Ok(value)
        }
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}

fn observe_in_transaction(
    connection: &DbConnection,
    reference: &context::Reference,
    resource: &Json,
) -> Result<Option<settlement::Settled>, String> {
    let mut row = connection.prepare(
        "SELECT metadata,upstream_id,terminal_state,settled,created_at FROM response_job_accounts WHERE job_id=?",
    )?;
    row.bind_text(1, &reference.binding.job_id)?;
    if row.step()? != SQLITE_ROW {
        return Err("Responses accounting identity is unavailable".into());
    }
    let metadata = Json::parse(row.text(0).as_bytes())?;
    let upstream_id = row.text(1);
    let previous_terminal = row.text(2);
    let settled = row.integer(3) != 0;
    let created_at = row.integer(4).max(0) as u64;
    drop(row);
    if !upstream_id.is_empty() && upstream_id != reference.binding.upstream_id {
        return Err("Responses accounting resource identity changed".into());
    }
    if settled {
        return Ok(None);
    }
    poll_queue::schedule(connection, &reference.binding.job_id)?;
    let status = resource
        .get("status")
        .and_then(Json::as_str)
        .unwrap_or("unknown");
    let terminal = matches!(status, "completed" | "failed" | "incomplete" | "cancelled");
    if !previous_terminal.is_empty() && previous_terminal != status {
        return Ok(None); // An older poll cannot regress a terminal observation.
    }
    let mut update = connection.prepare(
        "UPDATE response_job_accounts SET locator=?,upstream_id=?,state=?,terminal_state=?,updated_at=? WHERE job_id=?",
    )?;
    update.bind_text(1, &reference.locator)?;
    update.bind_text(2, &reference.binding.upstream_id)?;
    update.bind_text(3, status)?;
    update.bind_text(4, if terminal { status } else { "" })?;
    update.bind_i64(5, unix_seconds() as i64)?;
    update.bind_text(6, &reference.binding.job_id)?;
    update.done()?;
    drop(update);
    charges::changed_one(connection)?;
    if !terminal {
        return Ok(None);
    }
    let Some(usage) = settlement::explicit_usage(resource) else {
        return Ok(None); // Never estimate a final bill from a poll body or partial stream.
    };
    let settled = settlement::charge(connection, &metadata, status, created_at, usage)?;
    let mut update =
        connection.prepare("UPDATE response_job_accounts SET settled=1 WHERE job_id=?")?;
    update.bind_text(1, &reference.binding.job_id)?;
    update.done()?;
    drop(update);
    charges::changed_one(connection)?;
    let mut recovery = connection.prepare(
        "UPDATE response_job_recovery SET state='settled',last_code='usage_settled',last_status=?,next_at=0 WHERE job_id=? AND state='pending'",
    )?;
    recovery.bind_i64(1, settled.usage.status as i64)?;
    recovery.bind_text(2, &reference.binding.job_id)?;
    recovery.done()?;
    Ok(Some(settled))
}
