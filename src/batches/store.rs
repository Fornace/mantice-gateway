use super::*;
mod create;
pub(super) use create::create;

pub(super) fn get(db: &Database, owner: &str, id: &str) -> BatchResult<Json> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT endpoint,input_file_id,status,output_file_id,error_file_id,created_at,expires_at,
         terminal_at,metadata_json,error_json,max_concurrency,prefer_batch,
         (SELECT count(*) FROM call_batch_items WHERE batch_id=b.batch_id),
         (SELECT count(*) FROM call_batch_items WHERE batch_id=b.batch_id AND state='completed'),
         (SELECT count(*) FROM call_batch_items WHERE batch_id=b.batch_id AND state IN ('failed','cancelled','expired')),config_json
         FROM call_batches b WHERE batch_id=? AND owner=? AND purpose='openai_batch'")?;
    row.bind_text(1, id)?;
    row.bind_text(2, owner)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    let nullable = |i| {
        let s = row.text(i);
        if s.is_empty() {
            Json::Null
        } else {
            Json::string(s)
        }
    };
    let time = |i| {
        let n = row.integer(i);
        if n == 0 { Json::Null } else { Json::number(n) }
    };
    let status = row.text(2);
    let config = Json::parse(row.text(15).as_bytes())?;
    Ok(object([
        ("id", Json::string(id)),
        ("object", Json::string("batch")),
        ("endpoint", Json::string(row.text(0))),
        ("input_file_id", Json::string(row.text(1))),
        ("status", Json::string(&status)),
        ("output_file_id", nullable(3)),
        ("error_file_id", nullable(4)),
        ("created_at", time(5)),
        ("expires_at", time(6)),
        (
            "completion_window",
            config
                .get("completion_window")
                .cloned()
                .ok_or("stored batch completion_window missing")?,
        ),
        (
            "completed_at",
            if status == "completed" {
                time(7)
            } else {
                Json::Null
            },
        ),
        (
            "cancelled_at",
            if status == "cancelled" {
                time(7)
            } else {
                Json::Null
            },
        ),
        (
            "expired_at",
            if status == "expired" {
                time(7)
            } else {
                Json::Null
            },
        ),
        (
            "failed_at",
            if status == "failed" {
                time(7)
            } else {
                Json::Null
            },
        ),
        ("metadata", Json::parse(row.text(8).as_bytes())?),
        ("errors", Json::parse(row.text(9).as_bytes())?),
        ("max_concurrency", Json::number(row.integer(10))),
        ("prefer_batch", Json::Bool(row.integer(11) != 0)),
        (
            "request_counts",
            object([
                ("total", Json::number(row.integer(12))),
                ("completed", Json::number(row.integer(13))),
                ("failed", Json::number(row.integer(14))),
            ]),
        ),
    ]))
}
pub(super) fn list(db: &Database, owner: &str, limit: u64, after: &str) -> BatchResult<Json> {
    let connection = db.connect()?;
    if !after.is_empty() {
        get(db, owner, after)?;
    }
    let mut row = connection.prepare(
        "SELECT batch_id FROM call_batches WHERE owner=? AND purpose='openai_batch'
         AND (?='' OR (created_at,batch_id)<(SELECT created_at,batch_id FROM call_batches WHERE batch_id=? AND owner=?))
         ORDER BY created_at DESC,batch_id DESC LIMIT ?")?;
    row.bind_text(1, owner)?;
    row.bind_text(2, after)?;
    row.bind_text(3, after)?;
    row.bind_text(4, owner)?;
    row.bind_i64(5, limit as i64 + 1)?;
    let mut ids = Vec::new();
    while row.step()? == SQLITE_ROW {
        ids.push(row.text(0));
    }
    drop(row);
    let has_more = ids.len() > limit as usize;
    ids.truncate(limit as usize);
    let data = ids
        .iter()
        .map(|id| get(db, owner, id))
        .collect::<BatchResult<Vec<_>>>()?;
    Ok(object([
        ("object", Json::string("list")),
        ("has_more", Json::Bool(has_more)),
        (
            "first_id",
            ids.first().map(Json::string).unwrap_or(Json::Null),
        ),
        (
            "last_id",
            ids.last().map(Json::string).unwrap_or(Json::Null),
        ),
        ("data", Json::Array(data)),
    ]))
}
pub(super) fn cancel(db: &Database, owner: &str, id: &str) -> BatchResult<Json> {
    get(db, owner, id)?;
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut update = connection.prepare(
        "UPDATE call_batches SET status='cancelling',updated_at=? WHERE batch_id=? AND owner=?
         AND purpose='openai_batch' AND status IN ('in_progress','validating')",
    )?;
    update.bind_i64(1, unix_seconds() as i64)?;
    update.bind_text(2, id)?;
    update.bind_text(3, owner)?;
    update.done()?;
    drop(update);
    let mut row = connection.prepare("SELECT changes()")?;
    let updated = row.step()? == SQLITE_ROW && row.integer(0) == 1;
    drop(row);
    if !updated {
        return Err(BatchError {
            status: 409,
            message: "batch is already terminal or finalizing".into(),
        });
    }
    connection.exec("COMMIT")?;
    get(db, owner, id)
}
