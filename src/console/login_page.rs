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
    let html = render_auth_page(false, &next, "admin", error);
    html_response(status, html)
}

pub(crate) fn handle_setup_page(
    state: &AppState,
    _request: &HttpRequest,
    error: Option<&str>,
    status: u16,
) -> HttpResponse {
    let default_user = state
        .admin_auth
        .read()
        .expect("admin auth lock")
        .username
        .clone();
    let html = render_auth_page(true, "/routes", &default_user, error);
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
    let Some(form) = parse_form(&request.body) else {
        return handle_setup_page(state, request, Some("Enter a username and password."), 400);
    };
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
            render_auth_page(
                true,
                "/routes",
                username,
                Some("Choose a username (1-64 characters)."),
            ),
        );
    }
    if password.len() < 10 {
        return html_response(
            400,
            render_auth_page(
                true,
                "/routes",
                username,
                Some("Password must be at least 10 characters."),
            ),
        );
    }
    if password != confirm {
        return html_response(
            400,
            render_auth_page(true, "/routes", username, Some("Passwords do not match.")),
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
        return login_redirect("/routes");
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
    issue_session_redirect(state, request, &persisted_user, "/routes")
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

fn render_auth_page(setup: bool, next: &str, username: &str, error: Option<&str>) -> String {
    let action = if setup { "/setup" } else { "/login" };
    let title = if setup { "Set up Mantice" } else { "Sign in" };
    let subtitle = if setup {
        "Create your admin password to unlock this gateway."
    } else {
        "Mantice model gateway"
    };
    let button = if setup { "Create admin" } else { "Sign in" };
    let pw_auto = if setup {
        "new-password"
    } else {
        "current-password"
    };
    let next_escaped = html_escape(next);
    let user_escaped = html_escape(if username.is_empty() {
        "admin"
    } else {
        username
    });
    let error_html = error
        .map(|msg| {
            format!(
                "<div class=\"error\" role=\"alert\">{}</div>",
                html_escape(msg)
            )
        })
        .unwrap_or_default();
    let confirm_html = if setup {
        "<label><span>Confirm password</span><input name=\"confirm\" type=\"password\" autocomplete=\"new-password\" minlength=\"10\" required /></label>"
    } else {
        ""
    };
    let next_input = if setup {
        String::new()
    } else {
        format!("<input type=\"hidden\" name=\"next\" value=\"{next_escaped}\" />")
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<meta name="color-scheme" content="dark" />
<title>Mantice · {title}</title>
<style>
:root {{
  --bg: #0b0d10;
  --surface: #13161b;
  --field: #0f1216;
  --line: #232830;
  --text: #f3f4f6;
  --muted: #8b93a1;
  --accent: #f59e0b;
  --accent-ink: #111316;
  --danger-bg: #2a1417;
  --danger-line: #5b2229;
  --danger-text: #fca5a5;
}}
* {{ box-sizing: border-box; }}
body {{
  margin: 0; min-height: 100vh; display: grid; place-items: center; padding: 24px;
  font-family: -apple-system, BlinkMacSystemFont, "Inter", "Segoe UI", sans-serif;
  background: var(--bg); color: var(--text);
}}
main {{
  width: min(390px, 100%); background: var(--surface); border: 1px solid var(--line);
  border-radius: 12px; padding: 28px;
}}
.brand {{ display: flex; align-items: center; gap: 10px; margin-bottom: 22px; }}
.mark {{
  width: 28px; height: 28px; border-radius: 7px; background: var(--accent); color: var(--accent-ink);
  display: grid; place-items: center; font-weight: 800; font-size: 14px;
}}
.wordmark {{ font-size: 14px; font-weight: 700; letter-spacing: 0.01em; }}
h1 {{ margin: 0 0 6px; font-size: 20px; font-weight: 650; letter-spacing: -0.02em; }}
p {{ margin: 0 0 20px; font-size: 13px; color: var(--muted); line-height: 1.45; }}
form {{ display: grid; gap: 14px; }}
label {{ display: grid; gap: 6px; font-size: 12px; font-weight: 500; color: var(--muted); }}
input {{
  width: 100%; padding: 10px 12px; border-radius: 8px; border: 1px solid var(--line);
  background: var(--field); color: var(--text); font: inherit; font-size: 14px;
}}
input:focus {{ outline: none; border-color: var(--accent); }}
button {{
  margin-top: 6px; padding: 10px 14px; border-radius: 8px; border: 0; cursor: pointer;
  background: var(--accent); color: var(--accent-ink); font: inherit; font-size: 13.5px; font-weight: 650;
}}
button:hover {{ filter: brightness(1.06); }}
.error {{
  margin-bottom: 14px; padding: 10px 12px; border-radius: 8px; font-size: 12.5px;
  background: var(--danger-bg); border: 1px solid var(--danger-line); color: var(--danger-text);
}}
</style>
</head>
<body>
<main>
  <div class="brand"><div class="mark">M</div><span class="wordmark">Mantice</span></div>
  <h1>{title}</h1>
  <p>{subtitle}</p>
  {error_html}
  <form method="post" action="{action}">
    {next_input}
    <label><span>Username</span><input name="username" value="{user_escaped}" autocomplete="username" required /></label>
    <label><span>Password</span><input name="password" type="password" autocomplete="{pw_auto}" {minlen} required /></label>
    {confirm_html}
    <button type="submit">{button}</button>
  </form>
</main>
</body>
</html>"#,
        minlen = if setup { "minlength=\"10\"" } else { "" }
    )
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

fn safe_next_path(candidate: Option<&str>) -> String {
    match candidate {
        Some(path)
            if path.starts_with('/')
                && !path.starts_with("//")
                && !path.contains('\r')
                && !path.contains('\n') =>
        {
            path.to_string()
        }
        _ => "/".to_string(),
    }
}

fn url_encode_query(value: &str) -> String {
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
