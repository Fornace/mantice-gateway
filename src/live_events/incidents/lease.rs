use super::*;

pub(super) fn claim(
    ledger: &Ledger,
    scope: &str,
    request: &str,
    owner: &str,
) -> Result<Option<Json>, String> {
    if !ledger.claimable() {
        return Err("incident observations unavailable or pending".into());
    }
    store::transaction(&ledger.database, |connection| {
        let now = now_millis().min(i64::MAX as u64) as i64;
        let mut query = connection.prepare(
            "SELECT request_id,phase,policy_blocked,
            lease_until_ms,attempts,not_before_ms FROM session_diagnostic_incidents WHERE scope=?",
        )?;
        query.bind_text(1, scope)?;
        if query.step()? != SQLITE_ROW
            || query.text(0) != request
            || query.text(1) != "failed"
            || query.integer(2) != 0
            || query.integer(3) > now
            || query.integer(4) >= store::MAX_ATTEMPTS
            || query.integer(5) > now
        {
            return Ok(None);
        }
        let attempt = query.integer(4) + 1;
        drop(query);
        let token = secure_random::secret()?;
        let until = now.saturating_add(60_000);
        let mut write = connection.prepare("UPDATE session_diagnostic_incidents SET
            lease_hash=?1,lease_until_ms=?2,attempts=?3,owner_hash=?4,last_action='diagnostic_claimed'
            WHERE scope=?5 AND request_id=?6")?;
        write.bind_text(1, &sha256_hex(token.as_bytes()))?;
        write.bind_i64(2, until)?;
        write.bind_i64(3, attempt)?;
        write.bind_text(4, &sha256_hex(owner.as_bytes()))?;
        write.bind_text(5, scope)?;
        write.bind_text(6, request)?;
        write.done()?;
        if !ledger.claimable() {
            return Err("incident observation raced with claim".into());
        }
        Ok(Some(object([
            ("scope", Json::string(scope)),
            ("request_id", Json::string(request)),
            ("lease_token", Json::string(token)),
            ("lease_until_ms", Json::number(until)),
            ("attempt", Json::number(attempt)),
            ("authority", Json::string("diagnostic_only")),
            ("client_turn_verification_required", Json::Bool(true)),
        ])))
    })
}

pub(super) fn release(
    ledger: &Ledger,
    scope: &str,
    request: &str,
    token: &str,
    disposition: &str,
) -> Result<bool, String> {
    store::transaction(&ledger.database, |connection| {
        let now = now_millis().min(i64::MAX as u64) as i64;
        let mut query = connection.prepare(
            "SELECT request_id,lease_hash,lease_until_ms,phase,
            policy_blocked,attempts FROM session_diagnostic_incidents WHERE scope=?",
        )?;
        query.bind_text(1, scope)?;
        if query.step()? != SQLITE_ROW
            || query.text(0) != request
            || query.text(1) != sha256_hex(token.as_bytes())
            || query.integer(2) <= now
            || query.text(3) != "failed"
            || query.integer(4) != 0
        {
            return Ok(false);
        }
        let exhausted = query.integer(5) >= store::MAX_ATTEMPTS;
        drop(query);
        let phase = if exhausted || disposition == "needs_attention" {
            "needs_attention"
        } else {
            "failed"
        };
        let mut write = connection.prepare(
            "UPDATE session_diagnostic_incidents SET
            phase=?1,lease_hash='',lease_until_ms=0,not_before_ms=?2,last_action=?3,
            updated_at_ms=?4 WHERE scope=?5 AND request_id=?6",
        )?;
        write.bind_text(1, phase)?;
        write.bind_i64(2, now.saturating_add(30_000))?;
        write.bind_text(3, disposition)?;
        write.bind_i64(4, now)?;
        write.bind_text(5, scope)?;
        write.bind_text(6, request)?;
        write.done()?;
        Ok(true)
    })
}
