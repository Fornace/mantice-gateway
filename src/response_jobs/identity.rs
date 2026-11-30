use super::*;

/// A valid signature is not sufficient: private proposals use signed bindings
/// too. Only a retained canonical locator may reach provider I/O or continuation.
pub(super) fn retained(db: &Database, binding: &Binding, locator: &str) -> Result<bool, String> {
    let connection = db.connect()?;
    let mut row = connection.prepare(
        "SELECT 1 FROM response_job_accounts WHERE job_id=? AND locator=?
         AND upstream_id=? AND locator<>'' AND state<>'duplicate'",
    )?;
    row.bind_text(1, &binding.job_id)?;
    row.bind_text(2, locator)?;
    row.bind_text(3, &binding.upstream_id)?;
    Ok(row.step()? == SQLITE_ROW)
}

/// The transport fingerprint binds endpoint, account headers and protocol.
/// Provider/deployment aliases do not create a second bill for one resource.
/// Called under the same IMMEDIATE transaction as acceptance or settlement.
pub(super) fn find(
    connection: &DbConnection,
    key: &LocatorKey,
    binding: &Binding,
) -> Result<Option<context::Reference>, String> {
    if resource_index::pending(connection, Some(&binding.upstream_id))? {
        return Err("retained Responses identity migration pending".into());
    }
    let mut rows = connection.prepare(
        "SELECT job_id,locator,resource_fingerprint FROM response_job_accounts
         WHERE upstream_id=? AND resource_fingerprint IN (?,'!')
           AND locator<>'' AND state<>'duplicate' LIMIT 2",
    )?;
    rows.bind_text(1, &binding.upstream_id)?;
    rows.bind_text(2, &binding.transport_fingerprint)?;
    let mut found = None;
    while rows.step()? == SQLITE_ROW {
        let locator = rows.text(1);
        let existing = key
            .decode(&locator, &ApiPrincipal::Administrator)
            .ok_or("invalid retained Responses resource identity")?;
        if existing.job_id != rows.text(0)
            || existing.upstream_id != binding.upstream_id
            || existing.transport_fingerprint != rows.text(2)
            || existing.transport_fingerprint != binding.transport_fingerprint
        {
            return Err("retained Responses resource identity mismatch".into());
        }
        if found.is_some() {
            // Older local WIP may already have duplicate accepted rows. Never
            // choose a bill arbitrarily or silently erase historical charges.
            return Err("multiple retained owners of one Responses resource".into());
        }
        found = Some(context::Reference {
            binding: existing,
            locator,
        });
    }
    Ok(found)
}
