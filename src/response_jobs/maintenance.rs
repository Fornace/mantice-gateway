use super::*;

const BATCH: usize = 256;
const RECEIPT_RETENTION_SECONDS: u64 = 86_400;

/// Bounded bookkeeping cleanup only. Canonical owners, uncertain submissions,
/// unsettled bills and blocked recovery records are never evicted by age.
pub(super) fn prune(db: &Database) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec("PRAGMA busy_timeout=250; PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    restore_invalid_header_blocks(&connection)?;
    let mut queue = connection.prepare(
        "DELETE FROM response_job_recovery WHERE job_id IN (
           SELECT q.job_id FROM response_job_recovery q
           JOIN response_job_accounts a ON a.job_id=q.job_id
           WHERE a.settled=1 AND q.state='settled' LIMIT ?)",
    )?;
    queue.bind_i64(1, BATCH as i64)?;
    queue.done()?;
    drop(queue);
    let mut receipts = connection.prepare(
        "DELETE FROM response_job_accounts WHERE job_id IN (
           SELECT a.job_id FROM response_job_accounts a
           WHERE a.state IN ('not_sent','rejected','duplicate','resource_conflict')
             AND a.updated_at<? AND a.settled=0
             AND NOT EXISTS (SELECT 1 FROM response_job_recovery q WHERE q.job_id=a.job_id)
           ORDER BY a.updated_at,a.job_id LIMIT ?)",
    )?;
    receipts.bind_i64(
        1,
        unix_seconds().saturating_sub(RECEIPT_RETENTION_SECONDS) as i64,
    )?;
    receipts.bind_i64(2, BATCH as i64)?;
    receipts.done()?;
    drop(receipts);
    connection.exec("COMMIT")
}

/// Older pollers treated an invalid Retry-After as a terminal retrieval error.
/// Repair only those technical-only outcomes in bounded batches. In particular,
/// invalid_resource can mean a foreign identity and must never be reactivated.
fn restore_invalid_header_blocks(connection: &DbConnection) -> Result<(), String> {
    let mut update = connection.prepare(
        "UPDATE response_job_recovery SET state='pending',next_at=? WHERE job_id IN (
           SELECT q.job_id FROM response_job_recovery q
           JOIN response_job_accounts a ON a.job_id=q.job_id
           WHERE q.state='blocked' AND q.next_at=0 AND a.settled=0 AND a.locator<>''
             AND q.last_code IN ('invalid_retry_after','retrieval_invalid_json',
               'retrieval_invalid_envelope','unknown_resource_status') LIMIT ?)",
    )?;
    update.bind_i64(
        1,
        unix_seconds().saturating_add(30).min(i64::MAX as u64) as i64,
    )?;
    update.bind_i64(2, BATCH as i64)?;
    update.done()
}

/// Final output has already completed; repeatedly asking for absent billing
/// metadata must not consume the recovery budget needed by active jobs.
pub(super) fn missing_usage_retry(attempts: u64) -> u64 {
    unix_seconds().saturating_add((60_u64 << attempts.min(6)).min(3_600))
}
