//! Keeps `usage_events` and batch bodies a light debug trail. Totals live in
//! `usage_stats`; raw rows answer only a window's partial first hour, so they
//! are kept one day longer than the longest window (7d). The newest rows keep
//! their full accounting report within a byte budget; older ones keep numbers.

use crate::*;

#[cfg(test)]
mod tests;

const PASS_INTERVAL: Duration = Duration::from_secs(600);
/// Longer than the slowest SQLite busy-handler retry (100 ms), so writers waiting
/// on the lock get it between chunks.
const CHUNK_PAUSE: Duration = Duration::from_millis(150);
pub(crate) const RAW_RETENTION_SECONDS: u64 = 8 * STATS_DAY;
pub(crate) const PAYLOAD_BUDGET_BYTES: i64 = 200_000_000;
pub(crate) const BATCH_BODY_RETENTION_SECONDS: u64 = 3 * STATS_DAY;
const BATCH_FILE_RETENTION_SECONDS: u64 = 7 * STATS_DAY;
const BACKFILL_ROWS: i64 = 10_000;
const DELETE_ROWS: i64 = 1_000;
const REWRITE_ROWS: i64 = 500;
/// Free pages tolerated before incremental vacuum returns them (64 MiB).
const FREE_PAGES_KEPT: i64 = 16_384;
const VACUUM_PAGES: i64 = 2_048;

pub(crate) fn spawn(state: Arc<AppState>) {
    let _ = thread::Builder::new()
        .name("mantice-usage-retention".into())
        .spawn(move || {
            // Rows at or below this id are already stripped (this process only).
            let mut stripped_through = 0_i64;
            let mut next_pass = Instant::now();
            while !state.shutting_down.load(Ordering::Acquire) {
                if Instant::now() >= next_pass && state.generation.background_enabled() {
                    if let Err(error) = pass(&state, &mut stripped_through) {
                        eprintln!("usage retention pass failed: {error}");
                    }
                    next_pass = Instant::now() + PASS_INTERVAL;
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
}

fn running(state: &AppState) -> bool {
    !state.shutting_down.load(Ordering::Acquire) && state.generation.background_enabled()
}

/// Sleeps between chunks; false once the process is retiring.
fn pause(state: &AppState) -> bool {
    thread::sleep(CHUNK_PAUSE);
    running(state)
}

fn pass(state: &AppState, stripped_through: &mut i64) -> Result<(), String> {
    let db = &state.db;
    let started = Instant::now();
    let mut backfilled = 0;
    while backfill_usage_stats(db, BACKFILL_ROWS)? {
        backfilled += 1;
        if !pause(state) {
            return Ok(());
        }
    }
    if backfilled > 0 {
        eprintln!(
            "usage statistics backfill complete in {:?}",
            started.elapsed()
        );
    }
    let now = unix_seconds();
    let raw_before = now.saturating_sub(RAW_RETENTION_SECONDS);
    while compact_usage_stats(db, raw_before - raw_before % STATS_DAY)? {
        if !pause(state) {
            return Ok(());
        }
    }
    let mut deleted = 0;
    loop {
        let rows = delete_raw_usage(db, raw_before, DELETE_ROWS)?;
        deleted += rows;
        if rows < DELETE_ROWS || !pause(state) {
            break;
        }
    }
    let kept_after = *stripped_through;
    if let Some(boundary) = payload_boundary(db, *stripped_through, PAYLOAD_BUDGET_BYTES)? {
        if !rewrite_all(state, &USAGE_PAYLOAD, *stripped_through, boundary)? {
            return Ok(());
        }
        *stripped_through = boundary;
    }
    let batch_before = now.saturating_sub(BATCH_BODY_RETENTION_SECONDS) as i64;
    for rewrite in [&BATCH_ITEM_BODIES, &UPSTREAM_BATCH_METADATA] {
        if !rewrite_all(state, rewrite, 0, batch_before)? {
            return Ok(());
        }
    }
    prune_expired_batch_files(now.saturating_sub(BATCH_FILE_RETENTION_SECONDS));
    release_free_pages(state)?;
    if deleted > 0 || *stripped_through != kept_after {
        eprintln!(
            "usage retention: deleted {deleted} raw rows, reports kept after id {}, in {:?}",
            stripped_through,
            started.elapsed()
        );
    }
    Ok(())
}

/// Deletes up to `rows` raw rows older than `before`, never before statistics
/// hold every row. Returns how many were deleted.
pub(crate) fn delete_raw_usage(db: &Database, before: u64, rows: i64) -> Result<i64, String> {
    let connection = db.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        if !usage_stats_ready(&connection)? {
            return Ok(0);
        }
        let mut delete = connection.prepare(
            "DELETE FROM usage_events WHERE id IN (SELECT id FROM usage_events WHERE at<? LIMIT ?)",
        )?;
        delete.bind_i64(1, before.min(i64::MAX as u64) as i64)?;
        delete.bind_i64(2, rows)?;
        delete.done()?;
        drop(delete);
        changes(&connection)
    })();
    finish(&connection, result)
}

/// The newest id whose accounting report no longer fits the budget, counting
/// down from the newest row. Reads sizes from record headers, not the bodies.
pub(crate) fn payload_boundary(
    db: &Database,
    after: i64,
    budget: i64,
) -> Result<Option<i64>, String> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT id FROM (SELECT id,SUM(length(CAST(accounting_json AS BLOB))) OVER (ORDER BY id DESC) AS kept
          FROM usage_events WHERE id>? AND length(CAST(accounting_json AS BLOB))>2) WHERE kept>? LIMIT 1",
    )?;
    row.bind_i64(1, after)?;
    row.bind_i64(2, budget)?;
    Ok((row.step()? == SQLITE_ROW).then(|| row.integer(0)))
}

/// A bounded in-place rewrite. `filter` may use `?2`, the caller's bound.
pub(crate) struct Rewrite {
    table: &'static str,
    set: &'static str,
    filter: &'static str,
}

/// Accounting reports beyond the budget; their numbers stay in the row.
pub(crate) const USAGE_PAYLOAD: Rewrite = Rewrite {
    table: "usage_events",
    set: "accounting_json='{}'",
    filter: "rowid<=?2 AND length(CAST(accounting_json AS BLOB))>2",
};

/// Request and result bodies of finished batches. Results already live in the
/// batch output files, and item states keep the batch request counts.
pub(crate) const BATCH_ITEM_BODIES: Rewrite = Rewrite {
    table: "call_batch_items",
    set: "request_json='{}',result_json='null'",
    filter: "(length(CAST(request_json AS BLOB))>2 OR length(CAST(result_json AS BLOB))>4)
      AND batch_id IN (SELECT batch_id FROM call_batches WHERE terminal_at>0 AND terminal_at<?2
       AND status IN ('completed','cancelled','expired','failed'))",
};

/// Settled upstream batch jobs; only unfinished jobs are ever read back.
pub(crate) const UPSTREAM_BATCH_METADATA: Rewrite = Rewrite {
    table: "upstream_batches",
    set: "metadata_json='{}'",
    filter: "state IN ('finished','failed') AND length(CAST(metadata_json AS BLOB))>2
      AND batch_id IN (SELECT batch_id FROM call_batches WHERE terminal_at>0 AND terminal_at<?2)",
};

fn prune_expired_batch_files(cutoff_unix: u64) {
    let Ok(entries) = fs::read_dir(batches::configured_batch_files_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(u64::MAX);
        if modified <= cutoff_unix {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Rewrites every matching row after `cursor`. False if interrupted.
fn rewrite_all(
    state: &AppState,
    rewrite: &Rewrite,
    cursor: i64,
    bound: i64,
) -> Result<bool, String> {
    let mut cursor = cursor;
    while let Some(last) = rewrite_rows(&state.db, rewrite, cursor, bound, REWRITE_ROWS)? {
        cursor = last;
        if !pause(state) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Rewrites up to `rows` matching rows after `cursor` in rowid order and
/// returns the last rowid examined, or None when nothing matched.
pub(crate) fn rewrite_rows(
    db: &Database,
    rewrite: &Rewrite,
    cursor: i64,
    bound: i64,
    rows: i64,
) -> Result<Option<i64>, String> {
    let Rewrite { table, set, filter } = rewrite;
    let connection = db.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut last = connection.prepare(&format!(
            "SELECT MAX(rowid) FROM (SELECT rowid FROM {table} WHERE rowid>?1 AND {filter}
              ORDER BY rowid LIMIT ?3)"
        ))?;
        last.bind_i64(1, cursor)?;
        last.bind_i64(2, bound)?;
        last.bind_i64(3, rows)?;
        last.step()?;
        let last_id = last.integer(0);
        drop(last);
        if last_id <= cursor {
            return Ok(None);
        }
        let mut update = connection.prepare(&format!(
            "UPDATE {table} SET {set} WHERE rowid>?1 AND rowid<=?4 AND {filter}"
        ))?;
        update.bind_i64(1, cursor)?;
        update.bind_i64(2, bound)?;
        update.bind_i64(4, last_id)?;
        update.done()?;
        Ok(Some(last_id))
    })();
    finish(&connection, result)
}

/// Returns free pages to the filesystem on databases with incremental
/// auto_vacuum; others reuse them for new rows.
fn release_free_pages(state: &AppState) -> Result<(), String> {
    let connection = state.db.connect()?;
    if pragma(&connection, "auto_vacuum")? != 2 {
        return Ok(());
    }
    while pragma(&connection, "freelist_count")? > FREE_PAGES_KEPT {
        connection.exec(&format!("PRAGMA incremental_vacuum({VACUUM_PAGES})"))?;
        if !pause(state) {
            break;
        }
    }
    Ok(())
}

fn pragma(connection: &DbConnection, name: &str) -> Result<i64, String> {
    let mut row = connection.prepare(&format!("PRAGMA {name}"))?;
    row.step()?;
    Ok(row.integer(0))
}

fn changes(connection: &DbConnection) -> Result<i64, String> {
    let mut row = connection.prepare("SELECT changes()")?;
    row.step()?;
    Ok(row.integer(0))
}

fn finish<T>(connection: &DbConnection, result: Result<T, String>) -> Result<T, String> {
    match result {
        Ok(value) => connection.exec("COMMIT").map(|()| value),
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}
