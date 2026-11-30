//! Request parsing for the federated subscription join: the vendor defaults
//! (protocol and transport), credential field validation and the per-vendor
//! account namespace, producing the FederatedRequest the planner consumes.

use super::FederatedRequest;
use crate::*;

fn required_string(value: &Json, key: &str) -> Result<String, HttpResponse> {
    value
        .get(key)
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
        .ok_or_else(|| HttpResponse::error(400, format!("{key} is required")))
}

fn optional_string(value: &Json, key: &str) -> Result<Option<String>, HttpResponse> {
    match value.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(text) => text
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_string)
            .map(Some)
            .ok_or_else(|| HttpResponse::error(400, format!("{key} must be a non-empty string"))),
    }
}

pub(super) fn parse_request(body: &[u8]) -> Result<FederatedRequest, HttpResponse> {
    let value = Json::parse(body).map_err(|error| HttpResponse::error(400, error))?;
    let kind = required_string(&value, "kind")?;
    if kind != "anthropic" {
        return Err(HttpResponse::error(400, "kind must be anthropic"));
    }
    let protocol = optional_string(&value, "protocol")?.unwrap_or_else(|| "anthropic".into());
    let base_url =
        optional_string(&value, "base_url")?.unwrap_or_else(|| "https://api.anthropic.com".into());
    let credential = value
        .get("credential")
        .ok_or_else(|| HttpResponse::error(400, "credential is required"))?;
    let mut fields: Vec<(&str, Json)> = Vec::new();
    for key in ["token_url", "client_id", "refresh_token", "access_token"] {
        fields.push((key, Json::string(required_string(credential, key)?)));
    }
    if let Some(secret) = optional_string(credential, "client_secret")? {
        fields.push(("client_secret", Json::string(secret)));
    }
    for key in ["expires_at", "issued_at"] {
        match credential.get(key) {
            None | Some(Json::Null) => {}
            Some(value) => match value.as_u64() {
                Some(number) => fields.push((key, Json::number(number))),
                None => return Err(HttpResponse::error(400, format!("{key} must be a number"))),
            },
        }
    }
    let account = value
        .get("account")
        .ok_or_else(|| HttpResponse::error(400, "account is required"))?;
    let identity = required_string(account, "identity")?;
    let email = optional_string(account, "email")?;
    let tier = required_string(account, "tier")?;
    let contributor = required_string(account, "contributor")?;
    Ok(FederatedRequest {
        kind,
        protocol,
        base_url,
        credential: object(fields),
        identity,
        email,
        tier,
        contributor,
    })
}
