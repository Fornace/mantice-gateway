use super::*;

const MAX_REFERENCE_BYTES: usize = 16_384;

pub(crate) struct Reference {
    pub(crate) owner: ApiPrincipal,
    pub(crate) provider_id: String,
    pub(crate) value: Json,
}

pub(crate) fn save_reference(
    database: &Database,
    id: &str,
    owner: &ApiPrincipal,
    kind: &str,
    provider_id: &str,
    reference: Json,
) -> Result<(), String> {
    let encoded = reference.encode();
    if encoded.len() > MAX_REFERENCE_BYTES {
        return Err("task reference exceeds storage limit".to_string());
    }
    let connection = database.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE;")?;
    let result = (|| {
        let mut update = connection.prepare(
            "UPDATE async_task_journal SET phase='ready',provider_id=?,reference_json=?
             WHERE id=? AND owner=? AND kind=? AND phase='submitting'",
        )?;
        update.bind_text(1, provider_id)?;
        update.bind_text(2, &encoded)?;
        update.bind_text(3, id)?;
        update.bind_text(4, &owner_key(owner))?;
        update.bind_text(5, kind)?;
        update.done()?;
        drop(update);
        let mut changes = connection.prepare("SELECT changes()")?;
        if changes.step()? != SQLITE_ROW || changes.integer(0) != 1 {
            return Err("task reservation is unavailable".to_string());
        }
        drop(changes);
        connection.exec("COMMIT;")
    })();
    if result.is_err() {
        let _ = connection.exec("ROLLBACK;");
    }
    result
}

/// Authorization is checked before parsing or returning provider references.
pub(crate) fn load_reference(
    database: &Database,
    id: &str,
    principal: &ApiPrincipal,
    kind: &str,
) -> Result<Option<Reference>, String> {
    let connection = database.connect()?;
    let mut query = connection.prepare(
        "SELECT owner,phase,provider_id,reference_json,terminal_at FROM async_task_journal WHERE id=? AND kind=?",
    )?;
    query.bind_text(1, id)?;
    query.bind_text(2, kind)?;
    if query.step()? != SQLITE_ROW {
        return Ok(None);
    }
    let owner = query.text(0);
    if !matches!(principal, ApiPrincipal::Administrator)
        && !constant_time_eq(&owner_key(principal), &owner)
    {
        return Ok(None);
    }
    let phase = query.text(1);
    if phase == "terminal"
        && (query.integer(4).max(0) as u64).saturating_add(TERMINAL_TTL) <= unix_seconds()
    {
        return Ok(None);
    }
    if phase != "ready" && phase != "terminal" {
        return Err("task reference is not ready".to_string());
    }
    let encoded = query.text(3);
    if encoded.len() > MAX_REFERENCE_BYTES {
        return Err("stored task reference exceeds limit".to_string());
    }
    Ok(Some(Reference {
        owner: decode_owner(&owner)?,
        provider_id: query.text(2),
        value: Json::parse(encoded.as_bytes())?,
    }))
}

fn decode_owner(value: &str) -> Result<ApiPrincipal, String> {
    match value {
        "administrator" => Ok(ApiPrincipal::Administrator),
        "anonymous" => Ok(ApiPrincipal::Anonymous),
        "internal" => Ok(ApiPrincipal::Internal),
        _ => value
            .strip_prefix("token:")
            .filter(|hash| hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()))
            .map(|hash| ApiPrincipal::ApiToken(hash.to_string()))
            .ok_or_else(|| "invalid stored task owner".to_string()),
    }
}

pub(crate) fn reference_unavailable(id: &str, kind: &str) -> HttpResponse {
    let path = if kind == "video" {
        "/v1/videos/generations"
    } else {
        "/v1/media/tasks"
    };
    HttpResponse::json(
        409,
        object([
            ("id", Json::string(id)),
            ("status_url", Json::string(format!("{path}/{id}"))),
            (
                "error",
                object([
                    ("code", Json::string("task_reference_unavailable")),
                    (
                        "message",
                        Json::string(
                            "Task submission may have been accepted, but its reference is unavailable. Do not resubmit automatically.",
                        ),
                    ),
                    ("retryable", Json::Bool(false)),
                ]),
            ),
        ]),
    )
}
