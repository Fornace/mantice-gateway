use super::*;

const BATCH: usize = 256;
const INVALID: &str = "!";

/// Derived search key; the signed locator remains the authoritative identity.
/// Startup backfill commits bounded batches so an interruption resumes progress.
pub(super) fn initialize(db: &Database, key: &LocatorKey) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    for name in ["resource_fingerprint", "proposed_locator"] {
        let mut column = connection
            .prepare("SELECT 1 FROM pragma_table_info('response_job_accounts') WHERE name=?")?;
        column.bind_text(1, name)?;
        let present = column.step()? == SQLITE_ROW;
        drop(column);
        if !present {
            connection.exec(&format!(
                "ALTER TABLE response_job_accounts ADD COLUMN {name} TEXT NOT NULL DEFAULT ''"
            ))?;
        }
    }
    connection.exec(
        "CREATE INDEX IF NOT EXISTS response_jobs_identity
           ON response_job_accounts(resource_fingerprint,upstream_id)
           WHERE locator<>'' AND state<>'duplicate'; COMMIT;",
    )?;
    loop {
        connection.exec("BEGIN IMMEDIATE")?;
        let count = backfill(&connection, key, None)?;
        connection.exec("COMMIT")?;
        if count < BATCH {
            break;
        }
    }
    Ok(())
}

/// Bounded repair for legacy writers sharing the DB after startup. Do not
/// infer absence while unverified rows could still own the requested resource.
pub(super) fn refresh(
    db: &Database,
    key: &LocatorKey,
    upstream_id: Option<&str>,
) -> Result<bool, String> {
    let connection = db.connect()?;
    if !pending(&connection, upstream_id)? {
        return Ok(true);
    }
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    backfill(&connection, key, upstream_id)?;
    let ready = !pending(&connection, upstream_id)?;
    // Commit migration progress even if a backlog still prevents this lookup.
    // The later acceptance/billing transaction must not roll this work back.
    connection.exec("COMMIT")?;
    Ok(ready)
}

pub(super) fn pending(
    connection: &DbConnection,
    upstream_id: Option<&str>,
) -> Result<bool, String> {
    let sql = if upstream_id.is_some() {
        "SELECT 1 FROM response_job_accounts WHERE resource_fingerprint='' AND upstream_id=?
         AND locator<>'' AND state<>'duplicate' LIMIT 1"
    } else {
        "SELECT 1 FROM response_job_accounts WHERE resource_fingerprint=''
         AND locator<>'' AND state<>'duplicate' LIMIT 1"
    };
    let mut row = connection.prepare(sql)?;
    if let Some(id) = upstream_id {
        row.bind_text(1, id)?;
    }
    Ok(row.step()? == SQLITE_ROW)
}

fn backfill(
    connection: &DbConnection,
    key: &LocatorKey,
    upstream_id: Option<&str>,
) -> Result<usize, String> {
    let sql = if upstream_id.is_some() {
        "SELECT job_id,upstream_id,locator FROM response_job_accounts
         WHERE resource_fingerprint='' AND upstream_id=? AND locator<>'' AND state<>'duplicate' LIMIT 256"
    } else {
        "SELECT job_id,upstream_id,locator FROM response_job_accounts
         WHERE resource_fingerprint='' AND locator<>'' AND state<>'duplicate' LIMIT 256"
    };
    let mut rows = connection.prepare(sql)?;
    if let Some(id) = upstream_id {
        rows.bind_text(1, id)?;
    }
    let mut verified = Vec::new();
    while rows.step()? == SQLITE_ROW {
        let job_id = rows.text(0);
        let fingerprint = key
            .decode(&rows.text(2), &ApiPrincipal::Administrator)
            .filter(|binding| binding.job_id == job_id && binding.upstream_id == rows.text(1))
            .map(|binding| binding.transport_fingerprint)
            .unwrap_or_else(|| INVALID.into());
        verified.push((job_id, fingerprint));
    }
    drop(rows);
    for (job_id, fingerprint) in &verified {
        let mut update = connection.prepare(
            "UPDATE response_job_accounts SET resource_fingerprint=? WHERE job_id=? AND resource_fingerprint=''",
        )?;
        update.bind_text(1, fingerprint)?;
        update.bind_text(2, job_id)?;
        update.done()?;
        drop(update);
        charges::changed_one(connection)?;
    }
    Ok(verified.len())
}
