use super::auth_form::render_auth_page;
use crate::*;

pub(crate) fn handle_login_page(
    state: &AppState,
    request: &HttpRequest,
    error: Option<&str>,
    status: u16,
) -> HttpResponse {
    let query = request_query(request);
    let next = safe_next_path(query.get("next").map(String::as_str));
    if session_username(state, request).is_some() {
        return redirect_to(&next);
    }
    let html = render_auth_page(false, &next, "admin", error, "");
    html_response(status, html)
}

pub(crate) fn handle_setup_page(
    state: &AppState,
    request: &HttpRequest,
    error: Option<&str>,
    status: u16,
) -> HttpResponse {
    let default_user = state
        .admin_auth
        .read()
        .expect("admin auth lock")
        .username
        .clone();
    let query = request_query(request);
    let next = setup_next(query.get("next").map(String::as_str));
    let html = render_setup(
        state,
        &next,
        &default_user,
        error,
        query.get("token").map(String::as_str),
    );
    html_response(status, html)
}

pub(crate) fn handle_page_login(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let Some(form) = parse_form(&request.body) else {
        return handle_login_page(state, request, Some("Invalid credentials."), 401);
    };
    let username = form.get("username").map(String::as_str).unwrap_or("");
    let password = form.get("password").map(String::as_str).unwrap_or("");
    let next = safe_next_path(form.get("next").map(String::as_str));
    if !valid_admin_credentials(state, username, password) {
        return html_response(
            401,
            render_auth_page(
                false,
                &next,
                username,
                Some("Invalid username or password."),
                "",
            ),
        );
    }
    let admin_username = state
        .admin_auth
        .read()
        .expect("admin auth lock")
        .username
        .clone();
    issue_session_redirect(state, request, &admin_username, &next)
}

pub(crate) fn handle_page_setup(state: &AppState, request: &HttpRequest) -> HttpResponse {
    let form = parse_form(&request.body);
    let field = |key: &str| {
        form.as_ref()
            .and_then(|form| form.get(key))
            .map(String::as_str)
    };
    let next = setup_next(field("next"));
    let token = field("token");
    if !valid_setup_token(state.setup_token_hash.as_deref(), token) {
        return html_response(
            403,
            render_setup(state, &next, "admin", Some("Invalid setup token."), None),
        );
    }
    let Some(form) = form else {
        return handle_setup_page(state, request, Some("Enter a username and password."), 400);
    };
    let token = form.get("token").map(String::as_str);
    let username = form
        .get("username")
        .map(String::as_str)
        .unwrap_or("admin")
        .trim();
    let password = form.get("password").map(String::as_str).unwrap_or("");
    let confirm = form.get("confirm").map(String::as_str).unwrap_or("");
    if username.is_empty() || username.len() > 64 {
        return html_response(
            400,
            render_setup(
                state,
                &next,
                username,
                Some("Choose a username (1-64 characters)."),
                token,
            ),
        );
    }
    if password.len() < 10 {
        return html_response(
            400,
            render_setup(
                state,
                &next,
                username,
                Some("Password must be at least 10 characters."),
                token,
            ),
        );
    }
    if password != confirm {
        return html_response(
            400,
            render_setup(
                state,
                &next,
                username,
                Some("Passwords do not match."),
                token,
            ),
        );
    }
    let password_hash = sha256_hex(password.as_bytes());
    let admin_token = match secure_random::secret() {
        Ok(secret) => secret,
        Err(error) => return HttpResponse::error(503, error),
    };
    let token_hash = sha256_hex(admin_token.as_bytes());
    let mut auth = state.admin_auth.write().expect("admin auth lock");
    if !auth.setup_required {
        return login_redirect(&next);
    }
    if let Err(error) = state
        .db
        .set_app_setting("admin_username", username)
        .and_then(|_| {
            state
                .db
                .set_app_setting("admin_password_hash", &password_hash)
        })
        .and_then(|_| state.db.set_app_setting("admin_token_hash", &token_hash))
    {
        return HttpResponse::error(503, format!("save admin credentials: {error}"));
    }
    auth.username = username.to_string();
    auth.password_hash = password_hash;
    auth.token_hash = token_hash;
    auth.setup_required = false;
    let persisted_user = auth.username.clone();
    drop(auth);
    issue_session_redirect(state, request, &persisted_user, &next)
}

fn issue_session_redirect(
    state: &AppState,
    request: &HttpRequest,
    username: &str,
    next: &str,
) -> HttpResponse {
    let session_token = match secure_random::secret() {
        Ok(secret) => secret,
        Err(error) => return HttpResponse::error(503, error),
    };
    let session_hash = sha256_hex(session_token.as_bytes());
    let expires_at = unix_seconds().saturating_add(state.session_ttl);
    if let Err(error) = state
        .db
        .store_admin_session(&session_hash, username, expires_at)
    {
        return HttpResponse::error(503, format!("session persistence failed: {error}"));
    }
    let mut response = redirect_to(next);
    response.headers.push((
        "Set-Cookie".to_string(),
        session_cookie_header(state, request, &session_token, state.session_ttl),
    ));
    response
}

fn html_response(status: u16, html: String) -> HttpResponse {
    let mut response = HttpResponse::text(status, "text/html; charset=utf-8", html.into_bytes());
    response
        .headers
        .push(("Referrer-Policy".into(), "no-referrer".into()));
    response.headers.push((
        "Content-Security-Policy".to_string(),
        "default-src 'self'; script-src 'none'; style-src 'unsafe-inline'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'".to_string(),
    ));
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

fn redirect_to(location: &str) -> HttpResponse {
    let mut response = HttpResponse::redirect(303, location);
    response
        .headers
        .push(("Cache-Control".to_string(), "no-store".to_string()));
    response
}

fn valid_setup_token(expected: Option<&str>, provided: Option<&str>) -> bool {
    expected.is_none_or(|hash| {
        provided.is_some_and(|token| constant_time_eq(hash, &sha256_hex(token.as_bytes())))
    })
}

fn render_setup(
    state: &AppState,
    next: &str,
    username: &str,
    error: Option<&str>,
    token: Option<&str>,
) -> String {
    let token_input = match (state.setup_token_hash.is_some(), token.filter(|token| !token.is_empty())) {
        (true, Some(token)) => format!("<input type=\"hidden\" name=\"token\" value=\"{}\" />", html_escape(token)),
        (true, None) => "<label><span>Setup token</span><input name=\"token\" type=\"password\" autocomplete=\"off\" required /></label>".into(),
        _ => String::new(),
    };
    render_auth_page(true, next, username, error, &token_input)
}

pub(crate) fn is_browser_navigation(request: &HttpRequest) -> bool {
    request
        .headers
        .get("sec-fetch-mode")
        .is_some_and(|mode| mode.eq_ignore_ascii_case("navigate"))
        || request
            .headers
            .get("accept")
            .is_some_and(|accept| accept.contains("text/html"))
}

pub(crate) fn login_redirect(next_path: &str) -> HttpResponse {
    let next = safe_next_path(Some(next_path));
    let location = if next == "/" {
        "/login".to_string()
    } else {
        format!("/login?next={}", url_encode_query(&next))
    };
    redirect_to(&location)
}

pub fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(super) fn setup_next(candidate: Option<&str>) -> String {
    validated_next(candidate).unwrap_or("/routes").to_owned()
}

fn safe_next_path(candidate: Option<&str>) -> String {
    validated_next(candidate).unwrap_or("/").to_owned()
}

fn validated_next(candidate: Option<&str>) -> Option<&str> {
    candidate.filter(|path| {
        path.starts_with('/')
            && !path.starts_with("//")
            && !path.contains(['\\', '#'])
            && !path
                .bytes()
                .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    })
}

pub(super) fn url_encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_token_is_optional_but_must_match_when_configured() {
        let token = "temporary setup secret";
        let hash = sha256_hex(token.as_bytes());
        assert!(valid_setup_token(None, None));
        assert!(!valid_setup_token(Some(&hash), None));
        assert!(!valid_setup_token(Some(&hash), Some("wrong")));
        assert!(valid_setup_token(Some(&hash), Some(token)));
    }

    #[test]
    fn setup_continuation_preserves_encoded_repo_query_and_rejects_external_paths() {
        let next = "/providers?addRepo=https%3A%2F%2Fexample.org%2Frepo.json";
        let response = setup_redirect(Some(next));
        let location = response
            .headers
            .iter()
            .find(|(k, _)| k == "Location")
            .unwrap();
        let form = parse_form(location.1.split_once('?').unwrap().1.as_bytes()).unwrap();
        assert_eq!(setup_next(form.get("next").map(String::as_str)), next);
        assert!(
            render_auth_page(true, next, "admin", None, "")
                .contains(&format!("name=\"next\" value=\"{next}\""))
        );
        for path in [
            "//example.org",
            "/\\example.org",
            "/\t/example.org",
            "https://example.org",
        ] {
            assert_eq!(setup_next(Some(path)), "/routes");
        }
    }
}
