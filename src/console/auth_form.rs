use crate::html_escape;

pub(super) fn render_auth_page(
    setup: bool,
    next: &str,
    username: &str,
    error: Option<&str>,
    token_input: &str,
) -> String {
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
    let next_input = format!("<input type=\"hidden\" name=\"next\" value=\"{next_escaped}\" />");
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
    {token_input}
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
