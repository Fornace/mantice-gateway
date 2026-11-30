//! Shared SQLite ownership of exact signatures and non-Gemini handoff markers.
use super::*;

const RETENTION_SECONDS: u64 = 72 * 60 * 60;
const MAX_ROWS: u64 = 65_536;
const CAPACITY_WATERMARK: u64 = MAX_ROWS - 1_024;
const MAX_TOOL_CALL_ID_BYTES: usize = 1_024;
/// Gemini signs a long thinking trace well past the 64 KiB this column first
/// allowed, and the completion it came with was being withheld to enforce that.
/// The live table measures 26k rows averaging 119 bytes, so the ceiling costs
/// nothing until a signature actually needs the room.
const MAX_SIGNATURE_BYTES: usize = 1_024 * 1_024;
/// Anything past the old ceiling is rare enough that the footprint check below
/// can stay off the ordinary write path entirely.
const LARGE_SIGNATURE_BYTES: usize = 64 * 1_024;
/// The row cap alone no longer bounds the footprint once a single row may hold
/// a megabyte, and this table shares a disk with the whole gateway database.
const MAX_TOTAL_BYTES: u64 = 512 * 1_024 * 1_024;
const TOTAL_BYTES_WATERMARK: u64 = MAX_TOTAL_BYTES - 64 * 1_024 * 1_024;

/// One definition for the live table and for the rebuild that widens it. Two
/// copies of these bounds would drift, and startup refuses to serve a row that
/// disagrees with them.
fn columns() -> String {
    format!(
        "scope TEXT NOT NULL CHECK(typeof(scope)='text' AND length(scope) BETWEEN 1 AND 66),
         tool_call_id TEXT NOT NULL CHECK(typeof(tool_call_id)='text' AND length(tool_call_id) BETWEEN 1 AND {MAX_TOOL_CALL_ID_BYTES}),
         signature TEXT NOT NULL CHECK(typeof(signature)='text' AND length(signature) BETWEEN 1 AND {MAX_SIGNATURE_BYTES}),
         digest TEXT NOT NULL CHECK(typeof(digest)='text' AND length(digest)=64),
         created_at INTEGER NOT NULL CHECK(typeof(created_at)='integer' AND created_at>=0),
         expires_at INTEGER NOT NULL CHECK(typeof(expires_at)='integer' AND expires_at>created_at),
         PRIMARY KEY(scope,tool_call_id)"
    )
}

const RETENTION_INDEX: &str = "CREATE INDEX IF NOT EXISTS gemini_thought_signatures_retention
     ON gemini_thought_signatures(expires_at,created_at,scope,tool_call_id)";

/// SQLite cannot alter a CHECK constraint, so a table that already exists keeps
/// whatever ceiling it was created with: raising it means rebuilding. Read the
/// live bound back from the stored schema so this runs once, and do the whole
/// swap in one transaction so a failure leaves the existing table untouched.
/// A gateway that starts on the old ceiling still serves everything that fits
/// under it, so this is reported and stepped over rather than fatal.
fn widen_signature_bound(database: &Database) -> Result<(), String> {
    let connection = database.connect()?;
    let mut schema = connection.prepare(
        "SELECT sql FROM sqlite_master WHERE type='table' AND name='gemini_thought_signatures'",
    )?;
    if schema.step()? != SQLITE_ROW
        || schema
            .text(0)
            .contains(&format!("BETWEEN 1 AND {MAX_SIGNATURE_BYTES}"))
    {
        return Ok(());
    }
    drop(schema);
    let rebuild = format!(
        "BEGIN IMMEDIATE;
         DROP TABLE IF EXISTS gemini_thought_signatures_rebuilt;
         CREATE TABLE gemini_thought_signatures_rebuilt({});
         INSERT INTO gemini_thought_signatures_rebuilt
           SELECT scope,tool_call_id,signature,digest,created_at,expires_at
           FROM gemini_thought_signatures;
         DROP TABLE gemini_thought_signatures;
         ALTER TABLE gemini_thought_signatures_rebuilt
           RENAME TO gemini_thought_signatures;
         {RETENTION_INDEX};
         COMMIT;",
        columns()
    );
    if let Err(error) = connection.exec(&rebuild) {
        let _ = connection.exec("ROLLBACK");
        return Err(error);
    }
    Ok(())
}

mod startup;

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(&format!(
        "PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS gemini_thought_signatures({});
         {RETENTION_INDEX};",
        columns()
    ))?;
    if let Err(error) = widen_signature_bound(database) {
        eprintln!("Gemini signature bound left at its existing ceiling: {error}");
    }
    // Failing to create the table is a fact about the database and stays the
    // caller's to propagate. What is *in* the table is not: this is an auxiliary
    // cache, and no row it holds is worth refusing to serve the fleet. One
    // mistyped or mis-digested row used to take the whole gateway offline at
    // boot, and a scope that loses its rows only replays on the transfer marker.
    if let Err(error) = startup::quarantine(database) {
        eprintln!("Gemini signature quarantine incomplete: {error}");
    }
    Ok(())
}

pub(super) fn inventory(connection: &DbConnection) -> Result<u64, String> {
    let mut count = connection.prepare("SELECT COUNT(*) FROM gemini_thought_signatures")?;
    Ok(if count.step()? == SQLITE_ROW {
        count.integer(0).max(0) as u64
    } else {
        0
    })
}

/// Handoff markers are capacity filler and go first; real signatures follow,
/// oldest first. The row cap is a storage bound, not a correctness one, and the
/// gateway used to answer a full table by withholding the completion that had
/// just filled it. A scope that loses its row replays on the transfer marker.
pub(super) fn evict_to_watermark(connection: &DbConnection, rows: u64) -> Result<(), String> {
    let mut evict = connection.prepare(
        "DELETE FROM gemini_thought_signatures WHERE rowid IN (
           SELECT rowid FROM gemini_thought_signatures
           ORDER BY signature<>?,created_at,tool_call_id,scope
           LIMIT ?)",
    )?;
    evict.bind_text(1, HANDOFF)?;
    evict.bind_i64(2, rows.saturating_sub(CAPACITY_WATERMARK) as i64)?;
    evict.done()
}

/// No scope means no persistence, never a failure. `ApiPrincipal::Administrator`
/// (every browser session), `::Internal` and `::Anonymous` all carry no token
/// hash, so `intake::resolve_signature_scope` yields None for them — refusing
/// here cost those callers the completion itself on the very first tool call.
fn storage_scope(session_key: Option<&str>) -> Option<String> {
    let session_key = session_key?;
    if session_key.len() != 64 || !session_key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        eprintln!("Gemini signature scope is not a 64-hex digest; nothing persisted this turn");
        return None;
    }
    Some(format!("s:{session_key}"))
}

/// Walk newest-first until the budget is spent, then drop everything strictly
/// older than that point: the eviction the retention window already performs,
/// arriving earlier. Ties on a second are kept rather than cleared, so a burst
/// can never evict the rows just written.
fn enforce_byte_budget(connection: &DbConnection) -> Result<(), String> {
    let mut rows = connection.prepare(
        "SELECT created_at,length(signature) FROM gemini_thought_signatures
         ORDER BY created_at DESC",
    )?;
    let mut kept = 0_u64;
    let mut cutoff = None;
    while rows.step()? == SQLITE_ROW {
        kept = kept.saturating_add(rows.integer(1).max(0) as u64);
        if kept > TOTAL_BYTES_WATERMARK {
            cutoff = Some(rows.integer(0));
            break;
        }
    }
    drop(rows);
    let Some(cutoff) = cutoff else {
        return Ok(());
    };
    let mut evict =
        connection.prepare("DELETE FROM gemini_thought_signatures WHERE created_at<?")?;
    evict.bind_i64(1, cutoff)?;
    evict.done()
}

fn validate_entry(tool_call_id: &str, signature: &str) -> Result<(), String> {
    if tool_call_id.is_empty() || tool_call_id.len() > MAX_TOOL_CALL_ID_BYTES {
        return Err("invalid Gemini thought-signature tool-call id".into());
    }
    if signature.is_empty() || signature.len() > MAX_SIGNATURE_BYTES {
        return Err("invalid Gemini thought signature".into());
    }
    Ok(())
}

/// The completion these signatures belong to has already been produced and
/// charged for. A write that cannot land costs the next turn its exact reasoning
/// trace, which the transfer marker covers; failing here costs the caller the
/// answer itself. Nothing about storage is worth that trade.
pub(super) fn remember(
    database: &Database,
    session_key: Option<&str>,
    entries: &BTreeMap<String, String>,
) -> Result<(), String> {
    if let Err(error) = store(database, session_key, entries) {
        eprintln!("Gemini signatures not persisted: {error}");
    }
    Ok(())
}

fn store(
    database: &Database,
    session_key: Option<&str>,
    entries: &BTreeMap<String, String>,
) -> Result<(), String> {
    if entries.is_empty() {
        return Ok(());
    }
    let Some(scope) = storage_scope(session_key) else {
        return Ok(());
    };
    let now = unix_seconds().min(i64::MAX as u64) as i64;
    let expires = unix_seconds()
        .saturating_add(RETENTION_SECONDS)
        .min(i64::MAX as u64) as i64;
    let connection = database.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut expired =
            connection.prepare("DELETE FROM gemini_thought_signatures WHERE expires_at<=?")?;
        expired.bind_i64(1, now)?;
        expired.done()?;
        drop(expired);
        for (tool_call_id, signature) in entries {
            // What will not fit is dropped, not fatal. The row limits here are
            // a storage bound, not a correctness one, and a completion the
            // model already produced must never be withheld to enforce them:
            // a missing row is never evidence of provenance either way.
            if validate_entry(tool_call_id, signature).is_err() {
                continue;
            }
            let mut existing = connection.prepare(
                "SELECT signature,typeof(signature),created_at,typeof(created_at),expires_at,typeof(expires_at),digest
                 FROM gemini_thought_signatures WHERE scope=? AND tool_call_id=?",
            )?;
            existing.bind_text(1, &scope)?;
            existing.bind_text(2, tool_call_id)?;
            let intact = existing.step()? == SQLITE_ROW
                && existing.text(1) == "text"
                && existing.text(3) == "integer"
                && existing.text(5) == "integer"
                && existing.integer(2) >= 0
                && existing.integer(4) > existing.integer(2)
                && existing.text(6) == sha256_hex(signature.as_bytes())
                && existing.text(0) == *signature;
            drop(existing);
            if intact {
                let mut update = connection.prepare(
                    "UPDATE gemini_thought_signatures SET expires_at=?
                     WHERE scope=? AND tool_call_id=? AND signature=?",
                )?;
                update.bind_i64(1, expires)?;
                update.bind_text(2, &scope)?;
                update.bind_text(3, tool_call_id)?;
                update.bind_text(4, signature)?;
                update.done()?;
                continue;
            }
            // A stored row that disagrees with what the model just signed is
            // stale or corrupt, and the newest observation is the one the client
            // will replay. Replace it: preserving a row that would make Google
            // reject the next turn is not worth withholding this completion.
            let mut insert = connection.prepare(
                "INSERT OR REPLACE INTO gemini_thought_signatures(scope,tool_call_id,signature,created_at,expires_at,digest)
                 VALUES(?,?,?,?,?,?)",
            )?;
            insert.bind_text(1, &scope)?;
            insert.bind_text(2, tool_call_id)?;
            insert.bind_text(3, signature)?;
            insert.bind_i64(4, now)?;
            insert.bind_i64(5, expires)?;
            insert.bind_text(6, &sha256_hex(signature.as_bytes()))?;
            // A row this build considers storable can still meet an older column
            // bound on a table the rebuild has not reached — and a constraint
            // refusal rolls back the statement, not the batch. Skip it, exactly
            // as an unstorable row is skipped above.
            let _ = insert.done();
        }
        let rows = inventory(&connection)?;
        if rows > MAX_ROWS {
            evict_to_watermark(&connection, rows)?;
        }
        // Only a signature past the old ceiling can move the footprint, and the
        // live table averages ~120 bytes a row: leave the ordinary write alone.
        if entries
            .values()
            .any(|signature| signature.len() > LARGE_SIGNATURE_BYTES)
        {
            enforce_byte_budget(&connection)?;
        }
        connection.exec("COMMIT")
    })();
    if result.is_err()
        && let Err(error) = connection.exec("ROLLBACK")
    {
        eprintln!("Gemini thought-signature rollback failed: {error}");
    }
    result
}

/// A read that cannot complete is a set of rows that are not there, and a
/// missing row is never evidence. Replay falls back to the transfer marker
/// rather than the conversation ending on a storage fault.
pub(super) fn load(
    database: &Database,
    session_key: Option<&str>,
    wanted: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>, String> {
    Ok(read(database, session_key, wanted).unwrap_or_else(|error| {
        eprintln!("Gemini signatures not loaded: {error}");
        BTreeMap::new()
    }))
}

fn read(
    database: &Database,
    session_key: Option<&str>,
    wanted: &BTreeSet<String>,
) -> Result<BTreeMap<String, String>, String> {
    let Some(scope) = storage_scope(session_key) else {
        return Ok(BTreeMap::new());
    };
    let now = unix_seconds().min(i64::MAX as u64) as i64;
    let connection = database.connect()?;
    let mut rows = connection.prepare(
        "SELECT tool_call_id,signature,typeof(tool_call_id),typeof(signature),
                created_at,expires_at,typeof(created_at),typeof(expires_at),digest
         FROM gemini_thought_signatures WHERE scope=?",
    )?;
    rows.bind_text(1, &scope)?;
    let mut found = BTreeMap::new();
    while rows.step()? == SQLITE_ROW {
        let tool_call_id = rows.text(0);
        let signature = rows.text(1);
        let valid = rows.text(2) == "text"
            && rows.text(3) == "text"
            && rows.text(6) == "integer"
            && rows.text(7) == "integer"
            && rows.integer(4) >= 0
            && rows.integer(5) > rows.integer(4)
            && rows.text(8) == sha256_hex(signature.as_bytes())
            && validate_entry(&tool_call_id, &signature).is_ok();
        // A row that fails its own digest or field checks must never be
        // replayed — that part is fail-closed. Skipping it leaves that one call
        // to the transfer marker, where failing stranded the whole conversation
        // on one bad row until somebody repaired the table by hand.
        if !valid {
            eprintln!("persisted Gemini signature for {tool_call_id} is invalid; skipped");
            continue;
        }
        if rows.integer(5) > now
            && wanted.contains(&tool_call_id)
            && found.insert(tool_call_id, signature).is_some()
        {
            // Unreachable under the (scope,tool_call_id) primary key. If the
            // index ever disagrees, the last read wins rather than the caller
            // losing the turn.
            eprintln!("duplicate persisted Gemini thought signature");
        }
    }
    Ok(found)
}
