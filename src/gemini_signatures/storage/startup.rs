//! Boot-time repair of the signature table. Nothing here refuses to start.
use super::*;

/// The bounds `columns()` declares, as a predicate over rows that already exist.
fn violates_bounds() -> String {
    format!(
        "typeof(scope)!='text' OR length(scope) NOT BETWEEN 1 AND 66
         OR typeof(tool_call_id)!='text' OR length(tool_call_id) NOT BETWEEN 1 AND {MAX_TOOL_CALL_ID_BYTES}
         OR typeof(signature)!='text' OR length(signature) NOT BETWEEN 1 AND {MAX_SIGNATURE_BYTES}
         OR typeof(digest)!='text' OR length(digest)!=64
         OR typeof(created_at)!='integer' OR created_at<0
         OR typeof(expires_at)!='integer' OR expires_at<=created_at"
    )
}

/// Delete what startup used to refuse to serve beside: rows outside the column
/// bounds, rows whose signature disagrees with its own digest, and the oldest
/// rows once the inventory is over its cap.
pub(super) fn quarantine(database: &Database) -> Result<(), String> {
    let connection = database.connect()?;
    let mut invalid = connection.prepare(&format!(
        "SELECT COUNT(*) FROM gemini_thought_signatures WHERE {}",
        violates_bounds()
    ))?;
    let broken = if invalid.step()? == SQLITE_ROW {
        invalid.integer(0)
    } else {
        0
    };
    drop(invalid);
    if broken > 0 {
        eprintln!("Gemini signature storage held {broken} invalid row(s); quarantined");
        connection.exec(&format!(
            "DELETE FROM gemini_thought_signatures WHERE {}",
            violates_bounds()
        ))?;
    }
    // A signature that fails its own digest cannot be replayed — that part is
    // genuinely fail-closed — but deleting the row is what failing closed means
    // for a cache entry. Refusing startup failed closed on every other row too,
    // and on every model the gateway serves.
    let mut integrity = connection
        .prepare("SELECT scope,tool_call_id,signature,digest FROM gemini_thought_signatures")?;
    let mut tampered = Vec::new();
    while integrity.step()? == SQLITE_ROW {
        if sha256_hex(integrity.text(2).as_bytes()) != integrity.text(3) {
            tampered.push((integrity.text(0), integrity.text(1)));
        }
    }
    drop(integrity);
    for (scope, tool_call_id) in &tampered {
        let mut delete = connection
            .prepare("DELETE FROM gemini_thought_signatures WHERE scope=? AND tool_call_id=?")?;
        delete.bind_text(1, scope)?;
        delete.bind_text(2, tool_call_id)?;
        delete.done()?;
    }
    if !tampered.is_empty() {
        eprintln!(
            "Gemini signature checksum mismatch on {} row(s); quarantined",
            tampered.len()
        );
    }
    let rows = inventory(&connection)?;
    if rows > MAX_ROWS {
        eprintln!("Gemini signature inventory at {rows} rows; evicting to the watermark");
        evict_to_watermark(&connection, rows)?;
    }
    Ok(())
}
