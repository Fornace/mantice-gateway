use crate::*;

pub(crate) const SESSION_COOKIE_NAME: &str = "__Host-mantice_session";
pub(crate) const SESSION_COOKIE_PLAIN_NAME: &str = "mantice_session";

pub(crate) fn use_secure_cookie(state: &AppState, request: &HttpRequest) -> bool {
    if !state.allow_fresh_install {
        return true;
    }
    request
        .headers
        .get("x-forwarded-proto")
        .is_some_and(|v| v.eq_ignore_ascii_case("https"))
}

pub(crate) fn session_cookie_header(
    state: &AppState,
    request: &HttpRequest,
    token: &str,
    max_age: u64,
) -> String {
    if use_secure_cookie(state, request) {
        format!(
            "{SESSION_COOKIE_NAME}={token}; Path=/; Max-Age={max_age}; Secure; HttpOnly; SameSite=Strict"
        )
    } else {
        format!(
            "{SESSION_COOKIE_PLAIN_NAME}={token}; Path=/; Max-Age={max_age}; HttpOnly; SameSite=Strict"
        )
    }
}

pub(crate) fn setup_required(state: &AppState) -> bool {
    state
        .admin_auth
        .read()
        .expect("admin auth lock")
        .setup_required
}

pub(crate) fn setup_redirect(next: Option<&str>) -> HttpResponse {
    let next = super::login_page::setup_next(next);
    let location = if next == "/routes" {
        "/setup".into()
    } else {
        format!("/setup?next={}", super::login_page::url_encode_query(&next))
    };
    let mut response = HttpResponse::redirect(303, &location);
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

pub(crate) fn valid_admin_credentials(state: &AppState, username: &str, password: &str) -> bool {
    let auth = state.admin_auth.read().expect("admin auth lock");
    if auth.setup_required || auth.password_hash.is_empty() {
        return false;
    }
    constant_time_eq(username, &auth.username)
        && constant_time_eq(&sha256_hex(password.as_bytes()), &auth.password_hash)
}

pub(crate) fn handle_login(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let Some(form) = parse_form(&request.body) else {
        return HttpResponse::error(401, "invalid credentials");
    };
    let username = form.get("username").map(String::as_str).unwrap_or("");
    let password = form.get("password").map(String::as_str).unwrap_or("");
    if !valid_admin_credentials(state, username, password) {
        return HttpResponse::error(401, "invalid credentials");
    }
    let session_token = match secure_random::secret() {
        Ok(secret) => secret,
        Err(error) => return HttpResponse::error(503, error),
    };
    let session_hash = sha256_hex(session_token.as_bytes());
    let expires_at = unix_seconds().saturating_add(state.session_ttl);
    let admin_username = state
        .admin_auth
        .read()
        .expect("admin auth lock")
        .username
        .clone();
    if let Err(error) = state
        .db
        .store_admin_session(&session_hash, &admin_username, expires_at)
    {
        return HttpResponse::error(503, format!("session persistence failed: {error}"));
    }
    let mut response = HttpResponse::json(
        200,
        object([
            ("authenticated", Json::Bool(true)),
            ("username", Json::string(&admin_username)),
        ]),
    );
    response.headers.push((
        "Set-Cookie".to_string(),
        session_cookie_header(state, request, &session_token, state.session_ttl),
    ));
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

pub(crate) fn handle_session(state: &AppState, request: &HttpRequest) -> HttpResponse {
    if setup_required(state) {
        return HttpResponse::json(
            200,
            object([
                ("authenticated", Json::Bool(false)),
                ("setup_required", Json::Bool(true)),
            ]),
        );
    }
    let auth = state.admin_auth.read().expect("admin auth lock").clone();
    let username = session_username(state, request).or_else(|| {
        api_token(request)
            .filter(|token| constant_time_eq(&sha256_hex(token.as_bytes()), &auth.token_hash))
            .map(|_| auth.username.clone())
    });
    let Some(username) = username else {
        return HttpResponse::json(200, object([("authenticated", Json::Bool(false))]));
    };
    let mut response = HttpResponse::json(
        200,
        object([
            ("authenticated", Json::Bool(true)),
            ("username", Json::string(username)),
        ]),
    );
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

pub(crate) fn handle_logout(state: &AppState, request: &HttpRequest) -> HttpResponse {
    if let Some(token) = session_token(request)
        && let Err(error) = state.db.delete_admin_session(&sha256_hex(token.as_bytes()))
    {
        return HttpResponse::error(503, format!("session revocation failed: {error}"));
    }
    let mut response = HttpResponse::json(200, object([("authenticated", Json::Bool(false))]));
    response.headers.push((
        "Set-Cookie".to_string(),
        format!("{SESSION_COOKIE_NAME}=; Path=/; Max-Age=0; Secure; HttpOnly; SameSite=Strict"),
    ));
    response.headers.push((
        "Set-Cookie".to_string(),
        format!("{SESSION_COOKIE_PLAIN_NAME}=; Path=/; Max-Age=0; HttpOnly; SameSite=Strict"),
    ));
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

pub(crate) fn session_username(state: &AppState, request: &HttpRequest) -> Option<String> {
    let token = session_token(request)?;
    let session_hash = sha256_hex(token.as_bytes());
    state
        .db
        .admin_session_username(&session_hash, unix_seconds())
        .unwrap_or_else(|error| {
            eprintln!("admin session lookup failed: {error}");
            None
        })
}

pub fn session_token(request: &HttpRequest) -> Option<&str> {
    request
        .headers
        .get("cookie")?
        .split(';')
        .find_map(|cookie| {
            let (name, value) = cookie.trim().split_once('=')?;
            ((name == SESSION_COOKIE_NAME || name == SESSION_COOKIE_PLAIN_NAME)
                && !value.is_empty())
            .then_some(value)
        })
}
