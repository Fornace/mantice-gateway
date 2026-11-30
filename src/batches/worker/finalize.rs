use super::*;

pub(super) fn settle(db: &Database, token: &str, batch: &str, owner: &str) -> BatchResult<()> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    queue::owns(&connection, token)?;
    let mut row = connection.prepare(
        "SELECT status,expires_at,final_status FROM call_batches WHERE batch_id=? AND owner=?",
    )?;
    row.bind_text(1, batch)?;
    row.bind_text(2, owner)?;
    if row.step()? != SQLITE_ROW {
        return Err(missing());
    }
    let status = row.text(0);
    let expired = row.integer(1) <= unix_seconds() as i64;
    let previous_final = row.text(2);
    drop(row);
    let stopping = if status == "finalizing" {
        match previous_final.as_str() {
            "cancelled" => Some("cancelled"),
            "expired" => Some("expired"),
            "completed" => None,
            _ => {
                return Err("batch finalization lost its terminal intent"
                    .to_string()
                    .into());
            }
        }
    } else if status == "cancelling" {
        Some("cancelled")
    } else if expired {
        Some("expired")
    } else {
        None
    };
    if let Some(reason) = stopping {
        let mut row = connection.prepare(
            "SELECT custom_id FROM call_batch_items WHERE batch_id=? AND state='pending'",
        )?;
        row.bind_text(1, batch)?;
        let mut pending = Vec::new();
        while row.step()? == SQLITE_ROW {
            pending.push(row.text(0));
        }
        drop(row);
        for id in pending {
            let result = error_line(&id, reason, "request was not dispatched");
            let mut update=connection.prepare("UPDATE call_batch_items SET state=?,result_json=?,finished_at=? WHERE batch_id=? AND custom_id=? AND state='pending'")?;
            update.bind_text(1, reason)?;
            update.bind_text(2, &result.encode())?;
            update.bind_i64(3, unix_seconds() as i64)?;
            update.bind_text(4, batch)?;
            update.bind_text(5, &id)?;
            update.done()?;
            drop(update);
            changed(&connection)?;
        }
    }
    let mut row=connection.prepare("SELECT 1 FROM call_batch_items WHERE batch_id=? AND state IN ('pending','running') LIMIT 1")?;
    row.bind_text(1, batch)?;
    let remaining = row.step()? == SQLITE_ROW;
    drop(row);
    if remaining {
        connection.exec("COMMIT")?;
        return Ok(());
    }
    let mut update = connection.prepare(
        "UPDATE call_batches SET status='finalizing',updated_at=?,final_status=? WHERE batch_id=?",
    )?;
    update.bind_i64(1, unix_seconds() as i64)?;
    update.bind_text(2, stopping.unwrap_or("completed"))?;
    update.bind_text(3, batch)?;
    update.done()?;
    drop(update);
    changed(&connection)?;
    connection.exec("COMMIT")?;
    let mut row = connection.prepare(
        "SELECT state,result_json FROM call_batch_items WHERE batch_id=? ORDER BY position",
    )?;
    row.bind_text(1, batch)?;
    let mut output = Vec::new();
    let mut errors = Vec::new();
    while row.step()? == SQLITE_ROW {
        let result = row.text(1);
        Json::parse(result.as_bytes())?;
        let destination = if row.text(0) == "completed" {
            &mut output
        } else {
            &mut errors
        };
        destination.extend_from_slice(result.as_bytes());
        destination.push(b'\n');
    }
    drop(row);
    let output_id = format!("file_{batch}_output");
    let error_id = format!("file_{batch}_errors");
    if !output.is_empty() {
        files::save(
            db,
            owner,
            &output_id,
            "batch-output.jsonl",
            "batch_output",
            &output,
        )?;
    }
    if !errors.is_empty() {
        files::save(
            db,
            owner,
            &error_id,
            "batch-errors.jsonl",
            "batch_output",
            &errors,
        )?;
    }
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    queue::owns(&connection, token)?;
    let mut update=connection.prepare(
        "UPDATE call_batches SET status=?,output_file_id=?,error_file_id=?,terminal_at=?,updated_at=?
         WHERE batch_id=? AND status='finalizing'")?;
    update.bind_text(1, stopping.unwrap_or("completed"))?;
    update.bind_text(2, if output.is_empty() { "" } else { &output_id })?;
    update.bind_text(3, if errors.is_empty() { "" } else { &error_id })?;
    update.bind_i64(4, unix_seconds() as i64)?;
    update.bind_i64(5, unix_seconds() as i64)?;
    update.bind_text(6, batch)?;
    update.done()?;
    drop(update);
    changed(&connection)?;
    connection.exec("COMMIT")?;
    Ok(())
}
