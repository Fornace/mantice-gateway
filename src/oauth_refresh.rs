// Background OAuth token refresh for providers with auth_kind "oauth2_refresh".
// Keeps access tokens fresh by rotating them via
// the provider's refresh_token before expiry — the same OAuth flow pi uses. The provider
// credential holds: token_url, client_id, refresh_token, access_token, expires_at (unix s).
// apply_provider_auth injects `Authorization: Bearer <access_token>`; this loop keeps that
// access_token current and persists the rotated tokens through the normal routing snapshot.
use crate::*;

mod health;
use health::record_refresh;
pub(crate) use health::refresh_health;
#[cfg(test)]
mod tests;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

const OAUTH_REFRESH_CHECK_SECONDS: u64 = 300;
// Refresh well before expiry so a transient failure has many retry windows before the token
// actually lapses (tokens observed at ~10 days).
const OAUTH_REFRESH_MARGIN_SECONDS: u64 = 172_800;

pub const OAUTH_REFRESH_AUTH_KIND: &str = "oauth2_refresh";

struct RefreshedToken {
    access: String,
    refresh: String,
    issued_at: u64,
    expires_at: u64,
}

fn form_encode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(key, value)| format!("{}={}", url_encode(key), url_encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

/// The token-endpoint request body for one provider's refresh grant.
/// Anthropic's OAuth client takes a JSON body with no client secret; the
/// OAuth-standard clients use form encoding, with the secret when present.
fn refresh_request_body(
    config: &ProviderConfig,
    refresh_token: &str,
) -> Result<(String, &'static str), String> {
    let client_id =
        credential_string(&config.credential, "client_id").ok_or("missing client_id")?;
    if config.kind == "anthropic" {
        return Ok((
            object([
                ("grant_type", Json::string("refresh_token")),
                ("refresh_token", Json::string(refresh_token)),
                ("client_id", Json::string(&client_id)),
            ])
            .encode(),
            "application/json",
        ));
    }
    let mut grants = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", client_id.as_str()),
    ];
    // Installed-app clients such as Google's require the client secret on the
    // refresh grant; confidential-server clients omit it from the credential.
    let client_secret = credential_string(&config.credential, "client_secret");
    if let Some(secret) = client_secret.as_deref() {
        grants.push(("client_secret", secret));
    }
    Ok((form_encode(&grants), "application/x-www-form-urlencoded"))
}

fn refresh_oauth_token(
    config: &ProviderConfig,
    limits: UpstreamHttpLimits,
) -> Result<RefreshedToken, String> {
    let token_url =
        credential_string(&config.credential, "token_url").ok_or("missing token_url")?;
    let refresh_token =
        credential_string(&config.credential, "refresh_token").ok_or("missing refresh_token")?;
    let (body, content_type) = refresh_request_body(config, &refresh_token)?;
    let headers = vec![("Content-Type".to_string(), content_type.to_string())];
    let response = curl_request(
        "POST",
        &token_url,
        &headers,
        body.as_bytes(),
        timeout_policy::bounded_ms(config.timeout_ms, 30_000),
        5_000,
        limits,
    )
    .map_err(|error| format!("token refresh transport: {}", error.code()))?;
    if !(200..300).contains(&response.status) {
        return Err(format!("token refresh returned HTTP {}", response.status));
    }
    parse_token_response(&response.body, &refresh_token, unix_seconds())
}

fn parse_token_response(
    body: &[u8],
    previous_refresh: &str,
    now: u64,
) -> Result<RefreshedToken, String> {
    let value = Json::parse(body)?;
    let access = value
        .get("access_token")
        .and_then(Json::as_str)
        .ok_or("token response missing access_token")?
        .to_string();
    // Refresh tokens usually rotate; keep the previous one if the server omits it.
    let refresh = value
        .get("refresh_token")
        .and_then(Json::as_str)
        .unwrap_or(previous_refresh)
        .to_string();
    let expires_in = value
        .get("expires_in")
        .and_then(Json::as_u64)
        .unwrap_or(3_600);
    Ok(RefreshedToken {
        access,
        refresh,
        issued_at: now,
        expires_at: now.saturating_add(expires_in),
    })
}

// The margin has to fit the token being refreshed. A flat two days against a
// subscription token that lives one hour is satisfied the second it is minted,
// so every provider on hour-long tokens was re-refreshed on every check: a
// token round-trip and a routing rewrite every five minutes, forever. Half the
// token's own lifetime keeps the many-retry-windows property the long margin
// was chosen for, at any lifetime.
fn refresh_margin(credential: &Json, expires_at: u64) -> u64 {
    let issued_at = credential
        .get("issued_at")
        .and_then(Json::as_u64)
        .unwrap_or(0);
    let lifetime = expires_at.saturating_sub(issued_at);
    if lifetime == 0 {
        return 0;
    }
    OAUTH_REFRESH_MARGIN_SECONDS.min(lifetime / 2)
}

fn needs_refresh(config: &ProviderConfig, now: u64) -> bool {
    if let Some(due) = plugin::active_plugin().refresh_due(config, now) {
        return due;
    }
    if config.auth_kind != OAUTH_REFRESH_AUTH_KIND {
        return false;
    }
    let issued_at = config
        .credential
        .get("issued_at")
        .and_then(Json::as_u64)
        .unwrap_or(0);
    let expires_at = config
        .credential
        .get("expires_at")
        .and_then(Json::as_u64)
        .unwrap_or(0);
    // Unknown expiry or missing issued_at -> refresh immediately to establish cadence.
    if expires_at == 0 || issued_at == 0 {
        return true;
    }
    now.saturating_add(refresh_margin(&config.credential, expires_at)) >= expires_at
}

fn apply_refreshed_token(provider: &mut ProviderConfig, token: RefreshedToken) -> bool {
    let expiry = plugin::active_plugin()
        .refresh_expiry(provider, token.issued_at, token.expires_at)
        .unwrap_or(token.expires_at);
    let Json::Object(map) = &mut provider.credential else {
        return false;
    };
    map.insert("access_token".to_string(), Json::string(token.access));
    map.insert("refresh_token".to_string(), Json::string(token.refresh));
    map.insert("expires_at".to_string(), Json::number(expiry));
    map.insert("issued_at".to_string(), Json::number(token.issued_at));
    true
}

pub fn force_refresh_provider_oauth(state: &AppState, provider_id: &str) -> Result<(), String> {
    let _guard = state
        .routing_update
        .lock()
        .map_err(|_| "routing update lock")?;
    if !state.generation.control_writes_enabled() {
        return Err("credential refresh paused for deploy handoff".into());
    }
    let mut latest = state.routing.read().map_err(|_| "routing lock")?.clone();
    let owner = plugin::active_plugin()
        .credential_owner(&latest, provider_id)
        .transpose()?
        .unwrap_or_else(|| provider_id.to_owned());
    let provider = latest
        .providers
        .iter_mut()
        .find(|item| item.id == owner)
        .ok_or_else(|| format!("provider {provider_id} not found"))?;
    if provider.auth_kind != OAUTH_REFRESH_AUTH_KIND {
        return Err(format!(
            "provider {provider_id} does not use oauth2_refresh"
        ));
    }
    if let Some(result) =
        plugin::active_plugin().refresh_credential(provider, state.upstream_http_limits)
    {
        result?;
        state.db.replace_routing(&latest)?;
        apply_routing_snapshot(state, latest);
        crate::clear_provider_circuits(state, provider_id);
        return Ok(());
    }
    let token = match refresh_oauth_token(provider, state.upstream_http_limits) {
        Ok(token) => token,
        Err(error) => {
            record_refresh(provider_id, false);
            return Err(error);
        }
    };
    record_refresh(provider_id, true);
    if !apply_refreshed_token(provider, token) {
        return Err("failed to apply refreshed token".to_string());
    }
    state
        .db
        .replace_routing(&latest)
        .map_err(|e| format!("persist routing: {e}"))?;
    apply_routing_snapshot(state, latest);
    crate::clear_provider_circuits(state, provider_id);
    Ok(())
}

fn refresh_all_oauth(state: &AppState) {
    refresh_all_oauth_with(state, refresh_oauth_token);
}

fn refresh_all_oauth_with(
    state: &AppState,
    mut refresh: impl FnMut(&ProviderConfig, UpstreamHttpLimits) -> Result<RefreshedToken, String>,
) {
    let provider_ids: Vec<_> = state
        .routing
        .read()
        .expect("routing lock")
        .providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect();
    for provider_id in provider_ids {
        // A refresh can invalidate the previous token upstream. Freeze must wait
        // for this transaction, including persistence, before transferring ownership.
        // Use one provider per lock so freeze never waits for the entire inventory.
        let _guard = state.routing_update.lock().expect("routing update lock");
        if !state.generation.background_enabled() {
            return;
        }
        let mut latest = state.routing.read().expect("routing lock").clone();
        let Some(provider) = latest
            .providers
            .iter_mut()
            .find(|item| item.id == provider_id)
        else {
            continue;
        };
        if !needs_refresh(provider, unix_seconds()) {
            continue;
        }
        if let Some(result) =
            plugin::active_plugin().refresh_credential(provider, state.upstream_http_limits)
        {
            if let Err(error) = result {
                eprintln!("plugin refresh failed for {provider_id}: {error}");
                continue;
            }
            if let Err(error) = state.db.replace_routing(&latest) {
                eprintln!("plugin refresh persist failed for {provider_id}: {error}");
                return;
            }
            apply_routing_snapshot(state, latest);
            continue;
        }
        let token = match refresh(provider, state.upstream_http_limits) {
            Ok(token) => token,
            Err(error) => {
                record_refresh(&provider_id, false);
                eprintln!("oauth refresh failed for {provider_id}: {error}");
                continue;
            }
        };
        record_refresh(&provider_id, true);
        // Do not recheck background_enabled here: an admitted rotation must
        // commit even if freeze arrived while the provider was responding.
        if !apply_refreshed_token(provider, token) {
            continue;
        }
        if let Err(error) = state.db.replace_routing(&latest) {
            eprintln!("oauth refresh persist failed for {provider_id}: {error}");
            return;
        }
        apply_routing_snapshot(state, latest);
    }
}

pub fn spawn_oauth_refresh(state: Arc<AppState>) {
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(10)); // let startup settle, then check on boot
        let mut last_oauth_check = 0_u64;
        loop {
            if state.shutting_down.load(Ordering::Relaxed) {
                break;
            }
            if state.generation.background_enabled() {
                let now = unix_seconds();
                if now.saturating_sub(last_oauth_check) >= OAUTH_REFRESH_CHECK_SECONDS {
                    last_oauth_check = now;
                    refresh_all_oauth(&state);
                }
                thread::sleep(Duration::from_secs(30));
            } else {
                thread::sleep(Duration::from_secs(1));
            }
        }
    });
}
