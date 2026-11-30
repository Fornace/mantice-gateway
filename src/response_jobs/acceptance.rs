use super::*;

/// Resolve an already-durable proposal independently of billing.
pub(super) fn resolve(
    db: &Database,
    reference: context::Reference,
    key: &LocatorKey,
) -> Result<context::Reference, String> {
    if !resource_index::refresh(db, key, Some(&reference.binding.upstream_id))? {
        return Err("retained Responses identity migration pending".into());
    }
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    let mut row = connection.prepare(
        "SELECT state,locator,upstream_id,proposed_locator,resource_fingerprint
         FROM response_job_accounts WHERE job_id=?",
    )?;
    row.bind_text(1, &reference.binding.job_id)?;
    if row.step()? != SQLITE_ROW
        || row.text(2) != reference.binding.upstream_id
        || row.text(3) != reference.locator
        || row.text(4) != reference.binding.transport_fingerprint
    {
        return Err("observed Responses identity is unavailable or changed".into());
    }
    let (status, locator) = (row.text(0), row.text(1));
    drop(row);
    if status != "identity_pending" {
        let binding = key
            .decode(&locator, &ApiPrincipal::Administrator)
            .filter(|binding| {
                binding.upstream_id == reference.binding.upstream_id
                    && binding.transport_fingerprint == reference.binding.transport_fingerprint
                    && key.same_owner(&locator, &reference.locator)
            })
            .ok_or("Responses identity resolution did not retain this owner")?;
        return Ok(context::Reference { binding, locator });
    }
    let existing = identity::find(&connection, key, &reference.binding)?;
    let duplicate = existing.is_some();
    let canonical = existing.unwrap_or_else(|| reference.clone());
    // Compare signed owner commitments: an internal worker cannot turn a
    // token-owned resource into an administrator-owned creation result.
    let owned = key.same_owner(&canonical.locator, &reference.locator);
    let mut update = connection.prepare(
        "UPDATE response_job_accounts SET locator=?,upstream_id=?,state=?,updated_at=?,resource_fingerprint=?
         WHERE job_id=? AND upstream_id=? AND state='identity_pending' AND settled=0",
    )?;
    update.bind_text(1, if owned { &canonical.locator } else { "" })?;
    update.bind_text(2, &reference.binding.upstream_id)?;
    update.bind_text(
        3,
        if !owned {
            "resource_conflict"
        } else if duplicate {
            "duplicate"
        } else {
            "accepted"
        },
    )?;
    update.bind_i64(4, unix_seconds() as i64)?;
    update.bind_text(5, &reference.binding.transport_fingerprint)?;
    update.bind_text(6, &reference.binding.job_id)?;
    update.bind_text(7, &reference.binding.upstream_id)?;
    update.done()?;
    drop(update);
    let mut changed = connection.prepare("SELECT changes()")?;
    if changed.step()? != SQLITE_ROW || changed.integer(0) != 1 {
        return Err("Responses acceptance identity is unavailable or already owned".into());
    }
    drop(changed);
    if owned {
        poll_queue::schedule(&connection, &canonical.binding.job_id)?;
    }
    connection.exec("COMMIT")?;
    if !owned {
        return Err("upstream Responses resource ownership conflicts with this submission".into());
    }
    Ok(canonical)
}
