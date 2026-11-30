//! Durable admission records for asynchronous paid work.
//!
//! Accepted references and terminal results survive compatible generation changes.
//! This journal cannot import references held only in an older binary's memory;
//! first rollout requires an explicit legacy-task migration strategy.
use crate::*;
mod references;
mod submission;
mod terminal;
pub(crate) use references::*;
pub(crate) use submission::Submission;
pub(crate) use terminal::*;

const MAX_PENDING: i64 = 4_096;
const MAX_ROWS: i64 = 8_192;
pub(crate) const TERMINAL_TTL: u64 = 86_400;
const RESERVATION_TTL: u64 = 300;

pub(crate) enum AdmissionError {
    Capacity,
    Storage,
}

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS async_task_journal(
        id TEXT PRIMARY KEY CHECK(length(id)=48),
        owner TEXT NOT NULL,
        kind TEXT NOT NULL CHECK(kind IN ('video','media')),
        phase TEXT NOT NULL CHECK(phase IN ('reserved','submitting','ready','terminal','unknown')),
        provider_id TEXT NOT NULL DEFAULT '',
        reference_json TEXT NOT NULL DEFAULT '{}',
        created_at INTEGER NOT NULL,
        terminal_at INTEGER,
        terminal_json TEXT NOT NULL DEFAULT '');
        CREATE INDEX IF NOT EXISTS async_task_journal_phase
        ON async_task_journal(phase,terminal_at);",
    )?;
    let connection = database.connect()?;
    connection.exec("BEGIN IMMEDIATE;")?;
    for (name, declaration) in [
        ("terminal_json", "TEXT NOT NULL DEFAULT ''"),
        ("terminal_body", "TEXT NOT NULL DEFAULT ''"),
        ("terminal_status", "INTEGER NOT NULL DEFAULT 0"),
        ("terminal_bytes", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let mut column = connection
            .prepare("SELECT 1 FROM pragma_table_info('async_task_journal') WHERE name=?")?;
        column.bind_text(1, name)?;
        let exists = column.step()? == SQLITE_ROW;
        drop(column);
        if !exists {
            connection.exec(&format!(
                "ALTER TABLE async_task_journal ADD COLUMN {name} {declaration}"
            ))?;
        }
    }
    connection.exec("UPDATE async_task_journal SET terminal_bytes=length(CAST(terminal_json AS BLOB)) WHERE terminal_bytes=0 AND terminal_json!='';")?;
    connection.exec("COMMIT;")
}

fn owner_key(principal: &ApiPrincipal) -> String {
    match principal {
        ApiPrincipal::ApiToken(hash) | ApiPrincipal::DeferredToken(hash, _) => {
            format!("token:{hash}")
        }
        ApiPrincipal::Administrator => "administrator".to_string(),
        ApiPrincipal::Anonymous => "anonymous".to_string(),
        ApiPrincipal::Internal => "internal".to_string(),
    }
}

/// Reserve capacity atomically before contacting a provider. Never evict submitted
/// work to admit a new request. Expired unused reservations may be reclaimed:
/// begin() must commit reserved -> submitting before any provider call, so a
/// concurrent old owner either wins that transition or fails without submitting.
pub(crate) fn reserve(
    database: &Database,
    id: &str,
    principal: &ApiPrincipal,
    kind: &str,
    now: u64,
) -> Result<(), AdmissionError> {
    let connection = database.connect().map_err(|_| AdmissionError::Storage)?;
    connection
        .exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE;")
        .map_err(|_| AdmissionError::Storage)?;
    let result = (|| {
        let mut prune = connection
            .prepare("DELETE FROM async_task_journal WHERE (phase='terminal' AND terminal_at<=?) OR (phase='reserved' AND created_at<=?)")
            .map_err(|_| AdmissionError::Storage)?;
        prune
            .bind_i64(1, now.saturating_sub(TERMINAL_TTL) as i64)
            .map_err(|_| AdmissionError::Storage)?;
        prune
            .bind_i64(2, now.saturating_sub(RESERVATION_TTL) as i64)
            .map_err(|_| AdmissionError::Storage)?;
        prune.done().map_err(|_| AdmissionError::Storage)?;
        drop(prune);
        let mut count = connection
            .prepare("SELECT COUNT(*),COALESCE(SUM(phase!='terminal'),0) FROM async_task_journal")
            .map_err(|_| AdmissionError::Storage)?;
        if count.step().map_err(|_| AdmissionError::Storage)? != SQLITE_ROW {
            return Err(AdmissionError::Storage);
        }
        if count.integer(0) >= MAX_ROWS || count.integer(1) >= MAX_PENDING {
            return Err(AdmissionError::Capacity);
        }
        drop(count);
        let mut insert = connection.prepare(
            "INSERT INTO async_task_journal(id,owner,kind,phase,created_at) VALUES(?,?,?,'reserved',?)",
        ).map_err(|_| AdmissionError::Storage)?;
        insert
            .bind_text(1, id)
            .map_err(|_| AdmissionError::Storage)?;
        insert
            .bind_text(2, &owner_key(principal))
            .map_err(|_| AdmissionError::Storage)?;
        insert
            .bind_text(3, kind)
            .map_err(|_| AdmissionError::Storage)?;
        insert
            .bind_i64(4, now as i64)
            .map_err(|_| AdmissionError::Storage)?;
        insert.step().map_err(|_| AdmissionError::Storage)?;
        drop(insert);
        connection
            .exec("COMMIT;")
            .map_err(|_| AdmissionError::Storage)
    })();
    if result.is_err() {
        let _ = connection.exec("ROLLBACK;");
    }
    result
}
