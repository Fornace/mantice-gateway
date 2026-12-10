use crate::*;

/// Subscription OAuth requests must carry Claude Code's billing marker as the
/// first system block; Anthropic gates subscription inference on it.
pub const ANTHROPIC_OAUTH_BILLING_SYSTEM: &str =
    "x-anthropic-billing-header: cc_version=2.1.340.3b0; cc_entrypoint=sdk-cli;";

/// Client identity and beta list matching local Claude Code CLI 2.1.340 traffic.
pub const ANTHROPIC_CLI_USER_AGENT: &str = "claude-cli/2.1.340 (external, sdk-cli)";
pub const ANTHROPIC_CLI_BETA: &str = "claude-code-20250219,oauth-2025-04-20,interleaved-thinking-2025-05-14,effort-2025-11-24,context-management-2025-06-27,prompt-caching-scope-2026-01-05";

pub fn anthropic_credential_key(config: &ProviderConfig) -> Option<String> {
    credential_string(&config.credential, "api_key")
        .or_else(|| credential_string(&config.credential, "token"))
        .or_else(|| credential_string(&config.credential, "access_token"))
}

pub fn anthropic_oauth_credential(config: &ProviderConfig) -> bool {
    let auth_kind = config
        .auth_kind
        .strip_suffix("_env")
        .unwrap_or(&config.auth_kind);
    if config.kind == "anthropic" && auth_kind == crate::oauth_refresh::OAUTH_REFRESH_AUTH_KIND {
        return true;
    }
    anthropic_credential_key(config).is_some_and(|key| key.starts_with("sk-ant-oat"))
}

pub fn apply_provider_auth(
    config: &ProviderConfig,
    headers: &mut Vec<(String, String)>,
) -> Result<(), String> {
    if let Some(result) = plugin::active_plugin().apply_auth(config, headers) {
        return result;
    }
    if plugin_servers::external_account(config) {
        return Err("plugin credentials require the owning plugin transport".into());
    }
    let key = anthropic_credential_key(config);
    match config
        .auth_kind
        .strip_suffix("_env")
        .unwrap_or(&config.auth_kind)
    {
        "none" => Ok(()),
        auth_kind @ ("bearer" | "oauth2_refresh") => {
            let token = key.ok_or("missing bearer credential")?;
            headers.push(("Authorization".to_string(), format!("Bearer {token}")));
            // Anthropic subscription OAuth rides the same OAuth lane as
            // `sk-ant-oat` keys: bearer auth plus the OAuth beta header.
            if config.kind == "anthropic"
                && auth_kind == crate::oauth_refresh::OAUTH_REFRESH_AUTH_KIND
            {
                headers.push(("anthropic-beta".to_string(), "oauth-2025-04-20".to_string()));
            }
            Ok(())
        }
        "anthropic_key" => {
            let key = key.ok_or("missing Anthropic credential")?;
            // Unscoped keys (for example sk-ant-usr) are rejected with HTTP
            // 400 until every request names the workspace it runs in.
            if let Some(workspace) = credential_string(&config.credential, "workspace_id")
                .filter(|workspace| !workspace.trim().is_empty())
            {
                headers.push((
                    "anthropic-workspace-id".to_string(),
                    workspace.trim().to_string(),
                ));
            }
            // Subscription OAuth tokens from `claude setup-token` (sk-ant-oat*)
            // authenticate as bearer with Anthropic's OAuth beta header; API
            // keys use x-api-key.
            if key.starts_with("sk-ant-oat") {
                headers.push(("Authorization".to_string(), format!("Bearer {key}")));
                headers.push(("anthropic-beta".to_string(), "oauth-2025-04-20".to_string()));
            } else {
                headers.push(("x-api-key".to_string(), key));
            }
            Ok(())
        }
        "gemini_key" => {
            headers.push((
                "x-goog-api-key".to_string(),
                key.ok_or("missing Gemini credential")?,
            ));
            Ok(())
        }
        "elevenlabs_key" => {
            headers.push((
                "xi-api-key".to_string(),
                key.ok_or("missing ElevenLabs credential")?,
            ));
            Ok(())
        }
        "fal_key" => {
            headers.push((
                "Authorization".to_string(),
                format!("Key {}", key.ok_or("missing fal credential")?),
            ));
            Ok(())
        }
        "header" => {
            headers.push((
                credential_string(&config.credential, "header").ok_or("missing header name")?,
                credential_string(&config.credential, "value").ok_or("missing header value")?,
            ));
            Ok(())
        }
        "aws_sigv4" => Ok(()),
        other => Err(format!("unsupported auth kind {other}")),
    }
}

pub fn credential_string(credential: &Json, key: &str) -> Option<String> {
    credential
        .get(key)
        .and_then(Json::as_str)
        .map(str::to_string)
        .or_else(|| {
            credential
                .get(&format!("{key}_env"))
                .and_then(Json::as_str)
                .and_then(|name| env::var(name).ok())
        })
}

pub fn provider_credentials_configured(config: &ProviderConfig) -> bool {
    if let Some(configured) = plugin::active_plugin().credentials_configured(config) {
        return configured;
    }
    if plugin_servers::external_account(config) {
        return false;
    }
    let present =
        |key: &str| credential_string(&config.credential, key).is_some_and(|v| !v.is_empty());
    match config
        .auth_kind
        .strip_suffix("_env")
        .unwrap_or(&config.auth_kind)
    {
        "none" => true,
        "bearer" | "oauth2_refresh" => {
            present("api_key") || present("token") || present("access_token")
        }
        "anthropic_key" | "gemini_key" | "elevenlabs_key" | "fal_key" => present("api_key"),
        "header" => present("header") && present("value"),
        "aws_sigv4" => present("access_key_id") && present("secret_access_key"),
        _ => false,
    }
}

pub fn resolved_provider_base_url(config: &ProviderConfig) -> Result<String, String> {
    if let Some(environment_key) = config.base_url.strip_prefix("env:") {
        return env::var(environment_key)
            .map(|value| value.trim_end_matches('/').to_string())
            .map_err(|_| {
                format!("missing provider base URL environment variable {environment_key}")
            });
    }
    Ok(config.base_url.trim_end_matches('/').to_string())
}
