use super::*;

fn stored_response(query: &DbStatement, offset: c_int) -> Result<Option<HttpResponse>, String> {
    let body = query.text(offset);
    if !body.is_empty() {
        let status = query.integer(offset + 1);
        if !matches!(status, 200 | 410 | 502) {
            return Err("invalid stored task response".to_string());
        }
        return Ok(Some(HttpResponse {
            status: status as u16,
            content_type: "application/json".to_string(),
            headers: Vec::new(),
            body: body.into_bytes(),
        }));
    }
    let legacy = query.text(offset + 2);
    if legacy.is_empty() {
        Ok(None)
    } else {
        decode_response(&legacy).map(Some)
    }
}

fn decode_response(encoded: &str) -> Result<HttpResponse, String> {
    let value = Json::parse(encoded.as_bytes())?;
    let status = value
        .get("status")
        .and_then(Json::as_u64)
        .filter(|status| matches!(status, 200 | 410 | 502))
        .ok_or_else(|| "invalid cached task status".to_string())? as u16;
    let body = required_json_string(&value, "body")?.into_bytes();
    Ok(HttpResponse {
        status,
        content_type: "application/json".to_string(),
        headers: Vec::new(),
        body,
    })
}

pub(crate) fn terminal_response(
    database: &Database,
    id: &str,
    principal: &ApiPrincipal,
    kind: &str,
) -> Result<Option<HttpResponse>, String> {
    let connection = database.connect()?;
    let mut query = connection.prepare("SELECT owner,terminal_at,phase,terminal_body,terminal_status,terminal_json FROM async_task_journal WHERE id=? AND kind=? AND phase IN ('terminal','submitting','unknown')")?;
    query.bind_text(1, id)?;
    query.bind_text(2, kind)?;
    if query.step()? != SQLITE_ROW {
        return Ok(None);
    }
    if !matches!(principal, ApiPrincipal::Administrator)
        && !constant_time_eq(&owner_key(principal), &query.text(0))
    {
        return Ok(None);
    }
    if query.text(2) != "terminal" {
        return Ok(Some(reference_unavailable(id, kind)));
    }
    if (query.integer(1).max(0) as u64).saturating_add(TERMINAL_TTL) <= unix_seconds() {
        return Ok(None);
    }
    stored_response(&query, 3)
}

/// First terminal snapshot wins; retain the full body before responding.
pub(crate) fn finish_response(
    database: &Database,
    id: &str,
    kind: &str,
    response: HttpResponse,
) -> Result<HttpResponse, String> {
    let body =
        std::str::from_utf8(&response.body).map_err(|_| "invalid terminal response encoding")?;
    if body.is_empty() || !matches!(response.status, 200 | 410 | 502) {
        return Err("invalid terminal task response".to_string());
    }
    let connection = database.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE;")?;
    let result = (|| {
        let mut update = connection.prepare("UPDATE async_task_journal SET phase='terminal',terminal_at=COALESCE(terminal_at,?),terminal_body=?,terminal_status=?,terminal_bytes=?,terminal_json='' WHERE id=? AND kind=? AND (phase='ready' OR (phase='terminal' AND terminal_bytes=0))")?;
        update.bind_i64(1, unix_seconds() as i64)?;
        update.bind_text(2, body)?;
        update.bind_i64(3, response.status as i64)?;
        update.bind_i64(4, body.len() as i64)?;
        update.bind_text(5, id)?;
        update.bind_text(6, kind)?;
        update.done()?;
        drop(update);
        let mut changed = connection.prepare("SELECT changes()")?;
        let inserted = changed.step()? == SQLITE_ROW && changed.integer(0) == 1;
        drop(changed);
        if inserted {
            connection.exec("COMMIT;")?;
            return Ok(None);
        }
        let mut saved = connection.prepare("SELECT terminal_body,terminal_status,terminal_json FROM async_task_journal WHERE id=? AND kind=? AND phase='terminal'")?;
        saved.bind_text(1, id)?;
        saved.bind_text(2, kind)?;
        if saved.step()? != SQLITE_ROW {
            return Err("terminal task record unavailable".to_string());
        }
        let snapshot = stored_response(&saved, 0)?
            .ok_or_else(|| "terminal task response unavailable".to_string())?;
        drop(saved);
        connection.exec("COMMIT;")?;
        Ok(Some(snapshot))
    })();
    if result.is_err() {
        let _ = connection.exec("ROLLBACK;");
    }
    result.map(|snapshot| snapshot.unwrap_or(response))
}
