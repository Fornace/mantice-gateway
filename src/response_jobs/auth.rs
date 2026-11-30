use super::*;

/// Retrieval/cancellation does not start another generation. Exhausted spend or
/// request quota must not strand a job already accepted under that quota.
/// Revoked, deleted, expired tokens and deleted owners are still denied.
pub(crate) fn authenticate(
    state: &AppState,
    request: &HttpRequest,
) -> Result<ApiPrincipal, HttpResponse> {
    if is_admin(state, request) {
        return Ok(ApiPrincipal::Administrator);
    }
    let Some(token) = api_token(request) else {
        return Err(HttpResponse::error(401, "missing API token"));
    };
    let hash = sha256_hex(token.as_bytes());
    let valid = (|| -> Result<bool, String> {
        let connection = state.db.connect()?;
        let mut query = connection.prepare(
            "SELECT 1 FROM tokens t JOIN users u ON u.id=t.user_id
             LEFT JOIN groups g ON g.id=u.group_id
             WHERE t.token_hash=? AND t.deleted_at=0 AND t.enabled=1
               AND (t.expires_at=0 OR t.expires_at>?) AND u.deleted_at=0
               AND (COALESCE(u.group_id,'')='' OR g.id IS NOT NULL)",
        )?;
        query.bind_text(1, &hash)?;
        query.bind_i64(2, unix_seconds() as i64)?;
        Ok(query.step()? == SQLITE_ROW)
    })();
    match valid {
        Ok(true) => Ok(ApiPrincipal::ApiToken(hash)),
        Ok(false) => Err(HttpResponse::error(
            401,
            "API token invalid, disabled or expired",
        )),
        Err(_) => Err(HttpResponse::error(
            503,
            "Responses owner authentication unavailable",
        )),
    }
}
