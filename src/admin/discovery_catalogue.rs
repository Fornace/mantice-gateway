//! Upstream model-catalogue fetching: the provider's adapter declares the
//! listing (provider_adapters::catalogue) and this module executes it,
//! cursor-paginated where the upstream API defines cursors. Failures surface
//! verbatim; there is no hardcoded model fallback.

use crate::*;
use provider_adapters::catalogue::{Listing, ListingUrl, Pagination, catalogue_for};

pub(crate) fn discover_provider_models(
    config: &ProviderConfig,
    limits: UpstreamHttpLimits,
) -> Result<Vec<DiscoveredModel>, String> {
    if let Some(result) = plugin::active_plugin().discover_models(config, limits) {
        return result;
    }
    if plugin_servers::external_account(config) {
        return Err("no plugin server owns this provider".into());
    }
    fetch_listing(config, &catalogue_for(config)?, limits)
}

fn fetch_listing(
    config: &ProviderConfig,
    listing: &Listing,
    limits: UpstreamHttpLimits,
) -> Result<Vec<DiscoveredModel>, String> {
    let mut url = match &listing.url {
        ListingUrl::Provider { path } => format!("{}{}", resolved_provider_base_url(config)?, path),
        ListingUrl::Fixed(fixed) => fixed.to_string(),
    };
    if !listing.query.is_empty() {
        let query = listing
            .query
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("&");
        let separator = if url.contains('?') { '&' } else { '?' };
        url = format!("{url}{separator}{query}");
    }
    if listing.cache_buster {
        url = with_query_param(&url, "client_version", env!("CARGO_PKG_VERSION"));
    }
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    for (name, value) in listing.headers {
        headers.push((name.to_string(), value.to_string()));
    }
    apply_provider_auth(config, &mut headers)?;
    let mut seen = std::collections::HashSet::new();
    let mut models = Vec::new();
    loop {
        let response = curl_request(
            "GET",
            &url,
            &headers,
            &[],
            timeout_policy::bounded_ms(config.timeout_ms, 30_000),
            3_000,
            limits,
        )
        .map_err(|error| format!("curl {}: {error}", error.code()))?;
        if !(200..300).contains(&response.status) {
            return Err(discovery_failure(response.status, &response.body));
        }
        let value = Json::parse(&response.body)?;
        models.extend(
            validated_model_ids(&value)?
                .into_iter()
                .map(DiscoveredModel::id),
        );
        match listing.pagination {
            Pagination::None => break,
            Pagination::PageToken {
                next_field,
                page_param,
                missing_stops,
            } => {
                let cursor = match value.get(next_field) {
                    Some(Json::Null) => None,
                    None if missing_stops => None,
                    None => {
                        return Err(format!(
                            "catalogue stopped before the end without a {next_field} cursor"
                        ));
                    }
                    Some(Json::String(token))
                        if !token.is_empty() && seen.insert(token.clone()) =>
                    {
                        Some(token.clone())
                    }
                    _ => {
                        return Err("catalogue contains an invalid or repeated cursor".to_string());
                    }
                };
                let Some(cursor) = cursor else { break };
                url = with_query_param(&url, page_param, &cursor);
            }
            Pagination::AfterId => {
                let has_more = value
                    .get("has_more")
                    .and_then(Json::as_bool)
                    .ok_or("anthropic catalogue response is missing has_more")?;
                if !has_more {
                    break;
                }
                let cursor = value
                    .get("last_id")
                    .and_then(Json::as_str)
                    .filter(|id| !id.is_empty() && seen.insert(id.to_string()))
                    .ok_or("anthropic catalogue continued without a fresh last_id cursor")?;
                url = with_query_param(&url, "after_id", cursor);
            }
        }
    }
    models.sort_by(|left, right| left.id.cmp(&right.id));
    if models
        .windows(2)
        .any(|pair| pair[0].id == pair[1].id && pair[0].reasoning != pair[1].reasoning)
    {
        return Err("catalogue contains conflicting capabilities for one model".into());
    }
    models.dedup_by(|left, right| left.id == right.id);
    Ok(models)
}

/// Replace one query parameter in place, or append it. Pagination cursors
/// must not accumulate across pages.
fn with_query_param(url: &str, name: &str, value: &str) -> String {
    let (base, query) = url.split_once('?').unwrap_or((url, ""));
    let prefix = format!("{name}=");
    let mut parts = query
        .split('&')
        .filter(|part| !part.is_empty() && !part.starts_with(&prefix))
        .map(str::to_string)
        .collect::<Vec<_>>();
    parts.push(format!("{prefix}{}", url_encode(value)));
    format!("{base}?{}", parts.join("&"))
}

/* A failed listing must explain itself: upstream error code or type, the
human-readable message, and the quota reset time when reported, so a
quota-limited provider reads as quota-limited everywhere it surfaces. */
pub(crate) fn discovery_failure(status: u16, body: &[u8]) -> String {
    let value = Json::parse(upstream_http::error_body_prefix(body).as_bytes()).ok();
    let code = value.as_ref().and_then(upstream_error_code);
    let text = value
        .as_ref()
        .and_then(find_string_in_json)
        .filter(|text| Some(text.as_str()) != code.as_deref());
    let resets = value.as_ref().and_then(resets_at_in);
    let mut message = format!("discovery returned {status}");
    if let Some(code) = code {
        message.push_str(&format!(": {code}"));
    }
    if let Some(text) = text {
        message.push_str(&format!(": {text}"));
    }
    if let Some(resets) = resets {
        message.push_str(&format!(", resets {}", format_unix_seconds(resets)));
    }
    message
}

fn upstream_error_code(value: &Json) -> Option<String> {
    match value {
        Json::Object(values) => values
            .get("code")
            .or_else(|| values.get("type"))
            .and_then(Json::as_str)
            .map(str::to_string)
            .or_else(|| values.values().find_map(upstream_error_code)),
        Json::Array(values) => values.iter().find_map(upstream_error_code),
        _ => None,
    }
}

fn resets_at_in(value: &Json) -> Option<u64> {
    match value {
        Json::Object(values) => values
            .get("resets_at")
            .and_then(Json::as_u64)
            .or_else(|| values.values().find_map(resets_at_in)),
        Json::Array(values) => values.iter().find_map(resets_at_in),
        _ => None,
    }
}

pub(crate) fn validated_model_ids(value: &Json) -> Result<Vec<String>, String> {
    let rows = value
        .get("data")
        .or_else(|| value.get("models"))
        .or_else(|| value.get("voices"))
        .and_then(Json::as_array)
        .ok_or("catalogue is missing a model array")?;
    let models = discovered_model_ids(value);
    if models.len() != rows.len() || models.iter().any(|model| model.trim().is_empty()) {
        return Err("catalogue contains a missing or empty model identifier".to_string());
    }
    if models.is_empty() {
        return Err("provider returned an empty model catalogue".to_string());
    }
    Ok(models)
}

pub(crate) fn discovered_model_ids(value: &Json) -> Vec<String> {
    value
        .get("data")
        .or_else(|| value.get("models"))
        .or_else(|| value.get("voices"))
        .and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .filter_map(|value| {
            value
                .get("id")
                .or_else(|| value.get("endpoint_id"))
                .or_else(|| value.get("voice_id"))
                .or_else(|| value.get("name"))
                .and_then(Json::as_str)
        })
        .map(|model| model.strip_prefix("models/").unwrap_or(model).to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_style_ids_still_win_over_other_keys() {
        let listing =
            Json::parse(br#"{"data":[{"id":"gpt-image-2.5-sunburst"}]}"#).expect("listing parses");
        assert_eq!(
            discovered_model_ids(&listing),
            vec!["gpt-image-2.5-sunburst".to_string()],
        );
    }
}
