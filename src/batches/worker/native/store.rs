use super::*;

pub(super) struct Job {
    pub(super) id: String,
    pub(super) batch: String,
    pub(super) provider: String,
    pub(super) upstream: String,
    pub(super) state: String,
    pub(super) meta: Json,
}
impl Job {
    pub(super) fn set(&mut self, key: &str, value: Json) -> BatchResult<()> {
        let Json::Object(meta) = &mut self.meta else {
            return Err("native metadata is not an object".into());
        };
        meta.insert(key.into(), value);
        Ok(())
    }
}
pub(super) fn create(
    state: &AppState,
    lease: &str,
    job: &Job,
    deployment: &str,
) -> BatchResult<()> {
    let c = state.db.connect()?;
    c.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    queue::owns(&c, lease)?;
    let mut insert = c.prepare("INSERT INTO upstream_batches(id,batch_id,provider_id,deployment_id,upstream_id,state,metadata_json,updated_at) VALUES(?,?,?,?,?,?,?,?)")?;
    for (i, value) in [
        &job.id,
        &job.batch,
        &job.provider,
        deployment,
        "",
        &job.state,
        &job.meta.encode(),
    ]
    .iter()
    .enumerate()
    {
        insert.bind_text(i as i32 + 1, value)?;
    }
    insert.bind_i64(8, unix_seconds() as i64)?;
    insert.done()?;
    drop(insert);
    for line in lines(job)? {
        let mut update = c.prepare("UPDATE call_batch_items SET native_job_id=? WHERE batch_id=? AND custom_id=? AND state='running' AND native_job_id=''")?;
        update.bind_text(1, &job.id)?;
        update.bind_text(2, &job.batch)?;
        update.bind_text(3, required(line, "id")?)?;
        update.done()?;
        drop(update);
        changed(&c)?;
    }
    c.exec("COMMIT")?;
    Ok(())
}
pub(super) fn save(db: &Database, lease: &str, job: &Job) -> BatchResult<()> {
    let c = db.connect()?;
    c.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    queue::owns(&c, lease)?;
    let mut update = c.prepare(
        "UPDATE upstream_batches SET upstream_id=?,state=?,metadata_json=?,updated_at=? WHERE id=?",
    )?;
    update.bind_text(1, &job.upstream)?;
    update.bind_text(2, &job.state)?;
    update.bind_text(3, &job.meta.encode())?;
    update.bind_i64(4, unix_seconds() as i64)?;
    update.bind_text(5, &job.id)?;
    update.done()?;
    drop(update);
    changed(&c)?;
    c.exec("COMMIT")?;
    Ok(())
}
pub(super) fn pending(db: &Database) -> BatchResult<Vec<Job>> {
    let c = db.connect()?;
    let mut row = c.prepare("SELECT id,batch_id,provider_id,upstream_id,state,metadata_json FROM upstream_batches WHERE state NOT IN ('finished','failed','unknown') ORDER BY updated_at LIMIT 16")?;
    let mut jobs = Vec::new();
    while row.step()? == SQLITE_ROW {
        jobs.push(Job {
            id: row.text(0),
            batch: row.text(1),
            provider: row.text(2),
            upstream: row.text(3),
            state: row.text(4),
            meta: Json::parse(row.text(5).as_bytes())?,
        });
    }
    Ok(jobs)
}
pub(super) fn lines(job: &Job) -> BatchResult<&[Json]> {
    job.meta
        .get("lines")
        .and_then(Json::as_array)
        .ok_or_else(|| BatchError::from("native job lost line bindings".to_string()))
}
pub(super) fn unfinished(db: &Database, job: &Job, id: &str) -> BatchResult<bool> {
    let c = db.connect()?;
    let mut row = c.prepare(
        "SELECT state,native_job_id FROM call_batch_items WHERE batch_id=? AND custom_id=?",
    )?;
    row.bind_text(1, &job.batch)?;
    row.bind_text(2, id)?;
    if row.step()? != SQLITE_ROW || row.text(1) != job.id {
        return Err("native line binding mismatch".to_string().into());
    }
    Ok(row.text(0) == "running")
}
pub(super) fn raw(
    state: &AppState,
    job: &mut Job,
    suffix: &str,
    response: &CurlResponse,
) -> BatchResult<()> {
    let id = format!("file_{}_{}_{}", job.id, suffix, sha256_hex(&response.body));
    files::save(
        &state.db,
        required(&job.meta, "owner")?,
        &id,
        suffix,
        "batch_upstream",
        &response.body,
    )?;
    let Json::Object(meta) = &mut job.meta else {
        return Err("invalid native metadata".to_string().into());
    };
    meta.insert(format!("{suffix}_file"), Json::string(id));
    meta.insert(format!("{suffix}_status"), Json::number(response.status));
    Ok(())
}
pub(super) fn stopping(db: &Database, job: &Job) -> BatchResult<bool> {
    let c = db.connect()?;
    let mut row = c.prepare("SELECT status,expires_at FROM call_batches WHERE batch_id=?")?;
    row.bind_text(1, &job.batch)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    Ok(row.text(0) == "cancelling" || row.integer(1) <= unix_seconds() as i64)
}
pub(super) fn fail(
    state: &AppState,
    lease: &str,
    job: &mut Job,
    code: &str,
    error: &str,
) -> BatchResult<()> {
    for line in lines(job)? {
        let id = required(line, "id")?;
        if unfinished(&state.db, job, id)? {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, code, error),
            )?;
        }
    }
    job.state = if code == "unknown_submission" {
        "unknown"
    } else {
        "failed"
    }
    .into();
    job.set("failure", Json::string(error))?;
    save(&state.db, lease, job)
}
