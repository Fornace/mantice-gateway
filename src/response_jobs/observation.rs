use super::*;

/// Capture a validated provider ID before derived identity lookup or billing.
/// This private proposal is NOT an owned locator and must never be published.
pub(super) fn capture(db: &Database, reference: &context::Reference) -> Result<(), String> {
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut update = connection.prepare(
        "UPDATE response_job_accounts SET upstream_id=?,proposed_locator=?,
         resource_fingerprint=?,state='identity_pending',updated_at=?
         WHERE job_id=? AND upstream_id='' AND state='submitting' AND settled=0",
    )?;
    update.bind_text(1, &reference.binding.upstream_id)?;
    update.bind_text(2, &reference.locator)?;
    update.bind_text(3, &reference.binding.transport_fingerprint)?;
    update.bind_i64(4, unix_seconds() as i64)?;
    update.bind_text(5, &reference.binding.job_id)?;
    update.done()?;
    drop(update);
    // A worker or a second frame may already have resolved this same proposal.
    // Verify actual persistence, including ignored writes, without overwriting it.
    let mut row = connection.prepare(
        "SELECT upstream_id,proposed_locator,resource_fingerprint FROM response_job_accounts WHERE job_id=?",
    )?;
    row.bind_text(1, &reference.binding.job_id)?;
    if row.step()? != SQLITE_ROW
        || row.text(0) != reference.binding.upstream_id
        || row.text(1) != reference.locator
        || row.text(2) != reference.binding.transport_fingerprint
    {
        return Err("observed Responses provider identity did not persist".into());
    }
    drop(row);
    connection.exec("COMMIT")
}

/// One local resolution attempt per tick. No provider request and no caller
/// reconstruction; the signed proposal retains the original owner commitment.
pub(super) fn tick(db: &Database) -> Result<(), String> {
    let connection = db.connect()?;
    let mut pending = connection
        .prepare("SELECT 1 FROM response_job_accounts WHERE state='identity_pending' LIMIT 1")?;
    if pending.step()? != SQLITE_ROW {
        return Ok(());
    }
    drop(pending);
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut row = connection.prepare(
        "SELECT job_id,proposed_locator FROM response_job_accounts
         WHERE state='identity_pending' ORDER BY updated_at,job_id LIMIT 1",
    )?;
    if row.step()? != SQLITE_ROW {
        return Ok(());
    }
    let (job_id, locator) = (row.text(0), row.text(1));
    drop(row);
    // Rotate a temporarily unresolvable receipt behind older pending work.
    let mut update = connection.prepare(
        "UPDATE response_job_accounts SET updated_at=? WHERE job_id=? AND state='identity_pending'",
    )?;
    update.bind_i64(1, unix_seconds() as i64)?;
    update.bind_text(2, &job_id)?;
    update.done()?;
    drop(update);
    charges::changed_one(&connection)?;
    connection.exec("COMMIT")?;
    let key = LocatorKey::load(db)?;
    let binding = key
        .decode(&locator, &ApiPrincipal::Administrator)
        .filter(|binding| binding.job_id == job_id)
        .ok_or("invalid observed Responses identity")?;
    acceptance::resolve(db, context::Reference { binding, locator }, &key).map(|_| ())
}
