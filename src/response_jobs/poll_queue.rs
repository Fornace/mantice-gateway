use super::*;

pub(super) struct Claim {
    pub job_id: String,
    pub locator: String,
    pub token: String,
    pub attempts: u64,
}

pub(super) fn initialize(db: &Database) -> Result<(), String> {
    db.exec(
        "PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS response_job_recovery(
           job_id TEXT PRIMARY KEY, state TEXT NOT NULL DEFAULT 'pending',
           next_at INTEGER NOT NULL, attempts INTEGER NOT NULL DEFAULT 0,
           last_code TEXT NOT NULL DEFAULT '', last_status INTEGER NOT NULL DEFAULT 0
         );
         CREATE INDEX IF NOT EXISTS response_recovery_due ON response_job_recovery(state,next_at);
         CREATE TABLE IF NOT EXISTS response_recovery_lease(
           id INTEGER PRIMARY KEY CHECK(id=1), token TEXT NOT NULL DEFAULT '',
           until_at INTEGER NOT NULL DEFAULT 0, next_at INTEGER NOT NULL DEFAULT 0
         );
         INSERT OR IGNORE INTO response_recovery_lease(id) VALUES(1);",
    )
}

/// Called inside the ownership observation transaction. A manual poll must not
/// erase a refusal or shorten an already scheduled Retry-After.
pub(super) fn schedule(connection: &DbConnection, job: &str) -> Result<(), String> {
    let mut insert = connection.prepare(
        "INSERT OR IGNORE INTO response_job_recovery(job_id,next_at)
         SELECT job_id,? FROM response_job_accounts WHERE job_id=? AND settled=0",
    )?;
    insert.bind_i64(1, unix_seconds().saturating_add(2) as i64)?;
    insert.bind_text(2, job)?;
    insert.done()
}

pub(super) fn halt(db: &Database, job: &str, code: &str) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL")?;
    let mut update = connection.prepare(
        "INSERT INTO response_job_recovery(job_id,next_at,state,last_code) VALUES(?,0,'blocked',?)
         ON CONFLICT(job_id) DO UPDATE SET state='blocked',last_code=excluded.last_code",
    )?;
    update.bind_text(1, job)?;
    update.bind_text(2, code)?;
    update.done()
}

/// A foreground snapshot wait must not let the autonomous worker violate a
/// newly observed provider delay or erase a stop recorded by another reader.
pub(super) fn defer(db: &Database, job: &str, until: u64) -> Result<Option<String>, String> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut update = connection.prepare(
        "UPDATE response_job_recovery SET next_at=MAX(next_at,?) WHERE job_id=? AND state='pending'",
    )?;
    update.bind_i64(1, until.min(i64::MAX as u64) as i64)?;
    update.bind_text(2, job)?;
    update.done()?;
    drop(update);
    let mut row = connection.prepare(
        "SELECT last_code FROM response_job_recovery WHERE job_id=? AND state='blocked'",
    )?;
    row.bind_text(1, job)?;
    let blocked = (row.step()? == SQLITE_ROW).then(|| row.text(0));
    drop(row);
    connection.exec("COMMIT")?;
    Ok(blocked)
}

pub(super) fn claim(db: &Database) -> Result<Option<Claim>, String> {
    let connection = db.connect()?;
    let now = unix_seconds().min(i64::MAX as u64) as i64;
    // An idle poller must not compete with inference for SQLite's writer lock.
    // This is only a hint: the transaction below still rechecks ownership/work.
    let mut due = connection.prepare(
        "SELECT 1 FROM response_job_recovery WHERE state='pending' AND next_at<=? LIMIT 1",
    )?;
    due.bind_i64(1, now)?;
    let has_work = due.step()? == SQLITE_ROW;
    drop(due);
    if !has_work {
        return Ok(None);
    }
    connection.exec("PRAGMA busy_timeout=250; PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut lease = connection.prepare(
        "SELECT 1 FROM response_recovery_lease WHERE id=1 AND until_at<=? AND next_at<=?",
    )?;
    lease.bind_i64(1, now)?;
    lease.bind_i64(2, now)?;
    let available = lease.step()? == SQLITE_ROW;
    drop(lease);
    if !available {
        connection.exec("COMMIT")?;
        return Ok(None);
    }
    let mut row = connection.prepare(
        "SELECT q.job_id,a.locator,q.attempts FROM response_job_recovery q
         JOIN response_job_accounts a ON a.job_id=q.job_id
         WHERE q.state='pending' AND q.next_at<=? AND a.settled=0 AND a.locator<>''
         ORDER BY q.next_at,q.job_id LIMIT 1",
    )?;
    row.bind_i64(1, now)?;
    if row.step()? != SQLITE_ROW {
        drop(row);
        connection.exec("COMMIT")?;
        return Ok(None);
    }
    let claim = Claim {
        job_id: row.text(0),
        locator: row.text(1),
        token: secure_random::secret()?,
        attempts: (row.integer(2).max(0) as u64).saturating_add(1),
    };
    drop(row);
    let mut lease = connection
        .prepare("UPDATE response_recovery_lease SET token=?,until_at=?,next_at=? WHERE id=1")?;
    lease.bind_text(1, &claim.token)?;
    lease.bind_i64(2, now.saturating_add(30))?;
    lease.bind_i64(3, now.saturating_add(1))?;
    lease.done()?;
    drop(lease);
    let mut attempt = connection
        .prepare("UPDATE response_job_recovery SET attempts=?,next_at=? WHERE job_id=?")?;
    attempt.bind_i64(1, claim.attempts.min(i64::MAX as u64) as i64)?;
    attempt.bind_i64(2, now.saturating_add(30))?;
    attempt.bind_text(3, &claim.job_id)?;
    attempt.done()?;
    drop(attempt);
    connection.exec("COMMIT")?;
    Ok(Some(claim))
}

pub(super) fn owns(connection: &DbConnection, token: &str) -> Result<bool, String> {
    let mut row = connection
        .prepare("SELECT 1 FROM response_recovery_lease WHERE id=1 AND token=? AND until_at>?")?;
    row.bind_text(1, token)?;
    row.bind_i64(2, unix_seconds().min(i64::MAX as u64) as i64)?;
    Ok(row.step()? == SQLITE_ROW)
}

pub(super) fn allowed(db: &Database, claim: &Claim) -> Result<bool, String> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT 1 FROM response_job_recovery q JOIN response_job_accounts a ON a.job_id=q.job_id
         JOIN response_recovery_lease l ON l.id=1 WHERE q.job_id=? AND q.state='pending'
         AND a.settled=0 AND l.token=? AND l.until_at>?",
    )?;
    row.bind_text(1, &claim.job_id)?;
    row.bind_text(2, &claim.token)?;
    row.bind_i64(3, unix_seconds().min(i64::MAX as u64) as i64)?;
    Ok(row.step()? == SQLITE_ROW)
}

pub(super) fn finish(
    db: &Database,
    claim: &Claim,
    code: &str,
    status: u16,
    next_at: Option<u64>,
) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    if !owns(&connection, &claim.token)? {
        connection.exec("COMMIT")?;
        return Ok(());
    }
    let mut update = connection.prepare(
        "UPDATE response_job_recovery SET state=CASE
           WHEN (SELECT settled FROM response_job_accounts WHERE job_id=?)=1 THEN 'settled'
           ELSE ? END,last_code=?,last_status=?,next_at=? WHERE job_id=? AND state='pending'",
    )?;
    update.bind_text(1, &claim.job_id)?;
    update.bind_text(
        2,
        if next_at.is_some() {
            "pending"
        } else {
            "blocked"
        },
    )?;
    update.bind_text(3, code)?;
    update.bind_i64(4, status as i64)?;
    update.bind_i64(5, next_at.unwrap_or(0).min(i64::MAX as u64) as i64)?;
    update.bind_text(6, &claim.job_id)?;
    update.done()?;
    drop(update);
    connection.exec("UPDATE response_recovery_lease SET token='',until_at=0 WHERE id=1")?;
    connection.exec("COMMIT")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_recovery_queue_does_not_need_the_writer_lock() {
        let path = std::env::temp_dir().join(format!(
            "mantice-idle-recovery-{}.db",
            secure_random::secret().unwrap()
        ));
        let db = Database::new(path.to_string_lossy().into_owned()).unwrap();
        let writer = db.connect().unwrap();
        writer.exec("BEGIN IMMEDIATE").unwrap();
        assert!(claim(&db).unwrap().is_none());
        writer.exec("ROLLBACK").unwrap();
        drop(writer);
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}
