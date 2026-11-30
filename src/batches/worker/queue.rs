use super::*;

pub(super) fn acquire(db: &Database, token: &str) -> BatchResult<bool> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut row =
        connection.prepare("SELECT 1 FROM call_batch_worker_lease WHERE id=1 AND until_at<=?")?;
    row.bind_i64(1, unix_seconds() as i64)?;
    let available = row.step()? == SQLITE_ROW;
    drop(row);
    if available {
        let mut update = connection
            .prepare("UPDATE call_batch_worker_lease SET owner=?,until_at=? WHERE id=1")?;
        update.bind_text(1, token)?;
        update.bind_i64(2, unix_seconds().saturating_add(30) as i64)?;
        update.done()?;
        drop(update);
        changed(&connection)?;
    }
    connection.exec("COMMIT")?;
    Ok(available)
}
pub(super) fn owns(connection: &DbConnection, token: &str) -> BatchResult<()> {
    let mut row = connection
        .prepare("SELECT 1 FROM call_batch_worker_lease WHERE id=1 AND owner=? AND until_at>?")?;
    row.bind_text(1, token)?;
    row.bind_i64(2, unix_seconds() as i64)?;
    if row.step()? != SQLITE_ROW {
        return Err("batch worker lease lost".to_string().into());
    }
    Ok(())
}
fn fenced(connection: &DbConnection, token: &str) -> BatchResult<()> {
    let mut row =
        connection.prepare("SELECT 1 FROM call_batch_worker_lease WHERE id=1 AND owner=?")?;
    row.bind_text(1, token)?;
    if row.step()? != SQLITE_ROW {
        return Err("batch worker lease lost".to_string().into());
    }
    Ok(())
}
pub(super) fn renew(db: &Database, token: &str) -> BatchResult<()> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    fenced(&connection, token)?;
    let mut update = connection
        .prepare("UPDATE call_batch_worker_lease SET until_at=? WHERE id=1 AND owner=?")?;
    update.bind_i64(1, unix_seconds().saturating_add(30) as i64)?;
    update.bind_text(2, token)?;
    update.done()?;
    drop(update);
    changed(&connection)?;
    connection.exec("COMMIT")?;
    Ok(())
}
pub(super) fn release(db: &Database, token: &str) -> BatchResult<()> {
    let connection = db.connect()?;
    let mut update = connection
        .prepare("UPDATE call_batch_worker_lease SET owner='',until_at=0 WHERE id=1 AND owner=?")?;
    update.bind_text(1, token)?;
    update.done()?;
    Ok(())
}
pub(super) fn recover(db: &Database, token: &str) -> BatchResult<()> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    owns(&connection, token)?;
    connection.exec(
        "UPDATE call_batch_items SET state='pending',started_at=0
         WHERE state='running' AND native_job_id='' AND dispatch_state='unstarted'",
    )?;
    let mut row = connection
        .prepare("SELECT batch_id,custom_id FROM call_batch_items WHERE state='running' AND native_job_id='' AND dispatch_state!='unstarted'")?;
    let mut interrupted = Vec::new();
    while row.step()? == SQLITE_ROW {
        interrupted.push((row.text(0), row.text(1)));
    }
    drop(row);
    for (batch, id) in interrupted {
        let result = error_line(
            &id,
            "interrupted_request",
            "gateway exited after dispatch; upstream outcome unknown; request was not replayed",
        );
        finish_on(&connection, &batch, &id, "failed", &result)?;
    }
    connection.exec("COMMIT")?;
    Ok(())
}
#[derive(Clone)]
pub(super) struct Batch {
    pub(super) id: String,
    pub(super) owner: String,
    pub(super) endpoint: String,
    pub(super) concurrency: u64,
    pub(super) prefer_batch: bool,
    pub(super) expires_at: u64,
}
pub(super) fn next_batch(db: &Database, after: &str) -> BatchResult<Option<Batch>> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT batch_id,owner,endpoint,max_concurrency-(SELECT count(*) FROM call_batch_items i
          WHERE i.batch_id=call_batches.batch_id AND i.state='running' AND i.native_job_id=''),prefer_batch,expires_at FROM call_batches
         WHERE purpose='openai_batch' AND status IN ('in_progress','cancelling','finalizing')
         AND (dispatch_after<=strftime('%s','now') OR status IN ('cancelling','finalizing') OR expires_at<=strftime('%s','now'))
         AND ((EXISTS (SELECT 1 FROM call_batch_items i WHERE i.batch_id=call_batches.batch_id AND i.state='pending')
          AND (SELECT count(*) FROM call_batch_items i WHERE i.batch_id=call_batches.batch_id AND i.state='running' AND i.native_job_id='')<max_concurrency)
          OR NOT EXISTS (SELECT 1 FROM call_batch_items i WHERE i.batch_id=call_batches.batch_id AND i.state='running'))
         ORDER BY CASE WHEN (created_at,batch_id)>(SELECT created_at,batch_id FROM call_batches WHERE batch_id=?)
          THEN 0 ELSE 1 END,created_at,batch_id LIMIT 1",
    )?;
    row.bind_text(1, after)?;
    if row.step()? != SQLITE_ROW {
        return Ok(None);
    }
    Ok(Some(Batch {
        id: row.text(0),
        owner: row.text(1),
        endpoint: row.text(2),
        concurrency: row.integer(3) as u64,
        prefer_batch: row.integer(4) != 0,
        expires_at: row.integer(5) as u64,
    }))
}
pub(super) struct Call {
    pub(super) id: String,
    pub(super) body: Json,
    pub(super) principal: ApiPrincipal,
}
pub(super) fn claim(
    state: &AppState,
    token: &str,
    batch: &str,
    owner: &str,
    model: Option<&str>,
) -> BatchResult<Option<Call>> {
    let connection = state.db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    owns(&connection, token)?;
    if !state.generation.background_enabled() || state.shutting_down.load(Ordering::Acquire) {
        connection.exec("COMMIT")?;
        return Ok(None);
    }
    let mut row=connection.prepare(
        "SELECT i.custom_id,i.request_json FROM call_batch_items i JOIN call_batches b ON b.batch_id=i.batch_id
         WHERE i.batch_id=? AND i.state='pending' AND b.status='in_progress' AND b.expires_at>?
         AND (?='' OR json_extract(i.request_json,'$.model')=?)
         ORDER BY i.position LIMIT 1")?;
    row.bind_text(1, batch)?;
    row.bind_i64(2, unix_seconds() as i64)?;
    row.bind_text(3, model.unwrap_or(""))?;
    row.bind_text(4, model.unwrap_or(""))?;
    if row.step()? != SQLITE_ROW {
        drop(row);
        connection.exec("COMMIT")?;
        return Ok(None);
    }
    let id = row.text(0);
    let body = Json::parse(row.text(1).as_bytes())?;
    drop(row);
    let mut admitted = None;
    let principal = if owner == "administrator" {
        ApiPrincipal::Administrator
    } else {
        match token_admission::admit_in_transaction(
            &connection,
            owner,
            unix_seconds(),
            required(&body, "model")?,
        ) {
            Ok(quota) => {
                admitted = Some(quota);
                ApiPrincipal::ApiToken(owner.to_string())
            }
            Err(error) => {
                let response = token_admission_error(error);
                let message = String::from_utf8_lossy(&response.body);
                finish_on(
                    &connection,
                    batch,
                    &id,
                    "failed",
                    &error_line(&id, "admission_rejected", &message),
                )?;
                connection.exec("COMMIT")?;
                return Ok(None);
            }
        }
    };
    let mut update=connection.prepare(
        "UPDATE call_batch_items SET state='running',started_at=?,dispatch_state='unstarted' WHERE batch_id=? AND custom_id=? AND state='pending'")?;
    update.bind_i64(1, unix_seconds() as i64)?;
    update.bind_text(2, batch)?;
    update.bind_text(3, &id)?;
    update.done()?;
    drop(update);
    changed(&connection)?;
    connection.exec("COMMIT")?;
    // Usage holds the token cache before writing SQLite. Release the writer
    // transaction first, preventing the inverse lock order from deadlocking.
    drop(connection);
    if let Some(quota) = admitted {
        state
            .tokens
            .write()
            .expect("tokens lock")
            .insert(owner.to_string(), quota);
    }
    Ok(Some(Call {
        id,
        body,
        principal,
    }))
}
pub(super) fn pending_models(db: &Database, batch: &str) -> BatchResult<Vec<String>> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT DISTINCT json_extract(request_json,'$.model') FROM call_batch_items
         WHERE batch_id=? AND state='pending'",
    )?;
    row.bind_text(1, batch)?;
    let mut models = Vec::new();
    while row.step()? == SQLITE_ROW {
        models.push(row.text(0));
    }
    Ok(models)
}

pub(super) fn mark_dispatch(
    state: &AppState,
    token: &str,
    batch: &str,
    id: &str,
) -> BatchResult<bool> {
    let connection = state.db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    owns(&connection, token)?;
    let mut row = connection.prepare(
        "SELECT status='in_progress' AND expires_at>? FROM call_batches WHERE batch_id=?",
    )?;
    row.bind_i64(1, unix_seconds() as i64)?;
    row.bind_text(2, batch)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    let dispatch = row.integer(0) != 0
        && state.generation.background_enabled()
        && !state.shutting_down.load(Ordering::Acquire);
    drop(row);
    // Cancellation and freeze can follow claim. Fence dispatch against their
    // committed intent, returning only explicitly unstarted work to pending.
    let mut update = connection.prepare(
        "UPDATE call_batch_items SET state=?,dispatch_state=?,started_at=CASE WHEN ? THEN started_at ELSE 0 END
         WHERE batch_id=? AND custom_id=? AND state='running' AND dispatch_state='unstarted'",
    )?;
    update.bind_text(1, if dispatch { "running" } else { "pending" })?;
    update.bind_text(2, if dispatch { "started" } else { "unstarted" })?;
    update.bind_i64(3, i64::from(dispatch))?;
    update.bind_text(4, batch)?;
    update.bind_text(5, id)?;
    update.done()?;
    drop(update);
    changed(&connection)?;
    connection.exec("COMMIT")?;
    Ok(dispatch)
}

pub(crate) fn blocking_calls(db: &Database) -> Result<u64, String> {
    let connection = db.connect()?;
    // Status polling is read-only. Freeze owns the one-time claim barrier.
    connection.exec("BEGIN")?;
    let mut row = connection.prepare(
        // Released custody means the old pool joined. Only its explicitly
        // unstarted claims can transfer through recover; unknown/started rows
        // always block, and an expired but retained owner still blocks.
        "SELECT count(*) FROM call_batch_items WHERE state='running' AND native_job_id=''
         AND (dispatch_state!='unstarted' OR EXISTS
          (SELECT 1 FROM call_batch_worker_lease WHERE id=1 AND owner!=''))",
    )?;
    if row.step()? != SQLITE_ROW {
        return Err("batch quiescence count missing".into());
    }
    let count = row.integer(0) as u64;
    drop(row);
    connection.exec("COMMIT")?;
    Ok(count)
}

pub(super) fn finish(
    db: &Database,
    token: &str,
    batch: &str,
    id: &str,
    state: &str,
    result: &Json,
) -> BatchResult<()> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    // A completed response can commit after TTL if no other worker took over.
    // Claims still require an unexpired lease; completion requires the fence.
    fenced(&connection, token)?;
    finish_on(&connection, batch, id, state, result)?;
    connection.exec("COMMIT")?;
    Ok(())
}
pub(in crate::batches) fn finish_on(
    connection: &DbConnection,
    batch: &str,
    id: &str,
    state: &str,
    result: &Json,
) -> BatchResult<()> {
    let mut update=connection.prepare(
        "UPDATE call_batch_items SET state=?,result_json=?,finished_at=? WHERE batch_id=? AND custom_id=? AND state IN ('running','pending')")?;
    update.bind_text(1, state)?;
    update.bind_text(2, &result.encode())?;
    update.bind_i64(3, unix_seconds() as i64)?;
    update.bind_text(4, batch)?;
    update.bind_text(5, id)?;
    update.done()?;
    drop(update);
    changed(connection)
}
