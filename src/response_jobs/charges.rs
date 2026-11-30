use super::*;

pub(super) struct Balance {
    pub tokens: u64,
    pub spend: f64,
}

/// The caller holds the accounting IMMEDIATE transaction. No implicit SQLite
/// coercion, integer-to-REAL overflow, or missing attribution row is accepted.
pub(super) fn apply(
    connection: &DbConnection,
    token_hash: &str,
    billing_group: &str,
    tokens: u64,
    cost: f64,
) -> Result<Option<Balance>, String> {
    if token_hash.is_empty() {
        return Ok(None); // Administrator/internal attribution has no token quota.
    }
    let mut row = connection.prepare(
        "SELECT tokens_used,spend_usd,typeof(tokens_used),typeof(spend_usd)
         FROM tokens WHERE token_hash=?",
    )?;
    row.bind_text(1, token_hash)?;
    if row.step()? != SQLITE_ROW {
        return Err("original Responses billing token is unavailable".into());
    }
    if row.text(2) != "integer" || row.integer(0) < 0 {
        return Err("invalid Responses token counter".into());
    }
    let tokens = i64::try_from(tokens)
        .ok()
        .and_then(|tokens| row.integer(0).checked_add(tokens))
        .ok_or("Responses token counter overflow")?;
    let spend = checked_spend(row.double(1), &row.text(3), cost)?;
    drop(row);
    let mut update =
        connection.prepare("UPDATE tokens SET tokens_used=?,spend_usd=? WHERE token_hash=?")?;
    update.bind_i64(1, tokens)?;
    update.bind_f64(2, spend)?;
    update.bind_text(3, token_hash)?;
    update.done()?;
    drop(update);
    changed_one(connection)?;
    if !billing_group.is_empty() {
        let mut row =
            connection.prepare("SELECT spend_usd,typeof(spend_usd) FROM groups WHERE id=?")?;
        row.bind_text(1, billing_group)?;
        if row.step()? != SQLITE_ROW {
            return Err("original Responses billing group is unavailable".into());
        }
        let total = checked_spend(row.double(0), &row.text(1), cost)?;
        drop(row);
        let mut update = connection.prepare("UPDATE groups SET spend_usd=? WHERE id=?")?;
        update.bind_f64(1, total)?;
        update.bind_text(2, billing_group)?;
        update.done()?;
        drop(update);
        changed_one(connection)?;
    }
    Ok(Some(Balance {
        tokens: tokens as u64,
        spend,
    }))
}

fn checked_spend(old: f64, storage_type: &str, cost: f64) -> Result<f64, String> {
    if !matches!(storage_type, "integer" | "real") || !old.is_finite() || old < 0.0 {
        return Err("invalid Responses spend counter".into());
    }
    let total = old + cost;
    if !cost.is_finite() || cost < 0.0 || !total.is_finite() || (cost > 0.0 && total <= old) {
        return Err("Responses spend counter overflow or precision loss".into());
    }
    Ok(total)
}

pub(super) fn changed_one(connection: &DbConnection) -> Result<(), String> {
    let mut changes = connection.prepare("SELECT changes()")?;
    if changes.step()? != SQLITE_ROW || changes.integer(0) != 1 {
        return Err("Responses billing attribution was not updated".into());
    }
    Ok(())
}
