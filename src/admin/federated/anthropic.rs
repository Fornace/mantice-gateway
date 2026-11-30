//! Claude subscription identity comes from the token's first-party profile, never the caller.
use super::FederatedRequest;
use crate::*;

const PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

struct Profile {
    account: String,
    organization: String,
    email: String,
    tier: String,
}

impl Profile {
    fn identity(&self) -> String {
        format!("{}:{}", self.organization, self.account)
    }

    fn stamp(&self, credential: &mut Json) {
        if let Json::Object(fields) = credential {
            fields.insert("anthropic_account_id".into(), Json::string(&self.account));
            fields.insert("anthropic_org_id".into(), Json::string(&self.organization));
        }
    }
}

fn profile(token: &str, limits: UpstreamHttpLimits) -> Result<Profile, HttpResponse> {
    let response = curl_request(
        "GET",
        PROFILE_URL,
        &[
            ("Authorization".into(), format!("Bearer {token}")),
            ("Accept".into(), "application/json".into()),
            ("Cache-Control".into(), "no-cache".into()),
        ],
        &[],
        10_000,
        5_000,
        limits,
    )
    .map_err(|error| {
        HttpResponse::error(502, format!("Claude profile transport: {}", error.code()))
    })?;
    if response.status != 200 {
        return Err(HttpResponse::error(
            502,
            format!(
                "Claude profile returned HTTP {}; identity was not verified",
                response.status
            ),
        ));
    }
    if response.body.len() > 65_536 {
        return Err(HttpResponse::error(
            502,
            "Claude profile exceeds the size limit",
        ));
    }
    let value = Json::parse(&response.body)
        .map_err(|_| HttpResponse::error(502, "Claude profile is not valid JSON"))?;
    let field = |container: &str, key: &str| {
        value
            .get(container)
            .and_then(|v| v.get(key))
            .and_then(Json::as_str)
            .filter(|v| !v.is_empty() && v.len() <= 254 && !v.chars().any(char::is_control))
            .map(str::to_string)
            .ok_or_else(|| {
                HttpResponse::error(502, format!("Claude profile missing {container}.{key}"))
            })
    };
    let organization_type = field("organization", "organization_type")?;
    let tier = match organization_type.as_str() {
        "claude_pro" => "pro",
        "claude_team" => "team",
        "claude_enterprise" => "enterprise",
        "claude_max" => match value
            .get("organization")
            .and_then(|v| v.get("rate_limit_tier"))
            .and_then(Json::as_str)
        {
            Some("default_claude_max_20x") => "max_20x",
            Some("default_claude_max_5x") => "max_5x",
            _ => "max",
        },
        _ => {
            return Err(HttpResponse::error(
                400,
                "Claude profile has no paid subscription",
            ));
        }
    };
    let uuid = |container: &str| -> Result<String, HttpResponse> {
        let value = field(container, "uuid")?;
        if value.len() != 36
            || value.bytes().enumerate().any(|(i, b)| {
                if [8, 13, 18, 23].contains(&i) {
                    b != b'-'
                } else {
                    !b.is_ascii_hexdigit()
                }
            })
        {
            return Err(HttpResponse::error(
                502,
                "Claude profile has an invalid UUID",
            ));
        }
        Ok(value.to_ascii_lowercase())
    };
    Ok(Profile {
        account: uuid("account")?,
        organization: uuid("organization")?,
        email: field("account", "email")?.to_lowercase(),
        tier: tier.into(),
    })
}

pub(super) fn verify_request(
    request: &mut FederatedRequest,
    limits: UpstreamHttpLimits,
) -> Result<(), HttpResponse> {
    if credential_string(&request.credential, "token_url").as_deref() != Some(TOKEN_URL)
        || credential_string(&request.credential, "client_id").as_deref() != Some(CLIENT_ID)
    {
        return Err(HttpResponse::error(
            400,
            "Claude requires its pinned OAuth endpoint and client",
        ));
    }
    let token = credential_string(&request.credential, "access_token")
        .ok_or_else(|| HttpResponse::error(400, "Claude access_token is required"))?;
    let verified = profile(&token, limits)?;
    request.identity = verified.identity();
    request.tier = verified.tier.clone();
    request.email = Some(verified.email.clone());
    verified.stamp(&mut request.credential);
    Ok(())
}

/// Resolve only org-only rows in the joining org, using their current live token.
/// No backup replay, refresh, owner change, or token replacement is involved.
/// An unverifiable candidate stops the join rather than creating a duplicate.
pub(super) fn normalize_legacy(
    registry: &mut RoutingRegistry,
    request: &FederatedRequest,
    limits: UpstreamHttpLimits,
) -> Result<(), HttpResponse> {
    let org = credential_string(&request.credential, "anthropic_org_id");
    for provider in registry
        .providers
        .iter_mut()
        .filter(|p| p.kind == "anthropic")
    {
        if credential_string(&provider.credential, "anthropic_account_id").is_some()
            || org.is_none()
            || credential_string(&provider.credential, "anthropic_org_id") != org
        {
            continue;
        }
        let token = credential_string(&provider.credential, "access_token").ok_or_else(|| {
            HttpResponse::error(409, "Legacy Claude identity requires its live access token")
        })?;
        let verified = profile(&token, limits)?;
        if Some(&verified.organization) != org.as_ref() {
            return Err(HttpResponse::error(
                409,
                "Legacy Claude organization disagrees with its live profile",
            ));
        }
        verified.stamp(&mut provider.credential);
    }
    // Dedup may refresh a contributor's own account, never transfer its owner.
    for provider in registry.providers.iter().filter(|p| p.kind == "anthropic") {
        if credential_lineage::credential_account_identity(provider).as_deref()
            != Some(&request.identity)
        {
            continue;
        }
        if provider.owner.as_deref() != Some(&request.contributor) {
            return Err(HttpResponse::json(
                409,
                object([
                    ("error", Json::string(super::IDENTITY_CONFLICT)),
                    (
                        "message",
                        Json::string("Claude account is already owned by another contributor"),
                    ),
                ]),
            ));
        }
        if request.credential.get("issued_at").and_then(Json::as_u64)
            < provider.credential.get("issued_at").and_then(Json::as_u64)
        {
            return Err(HttpResponse::error(
                409,
                "Claude grant predates the live Mantice credential; it cannot replace a rotated grant",
            ));
        }
    }
    Ok(())
}
