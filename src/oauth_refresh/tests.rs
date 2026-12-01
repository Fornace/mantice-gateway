use super::*;

fn provider(credential: Json) -> ProviderConfig {
    ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "openai-sub".to_string(),
        name: "OpenAI subscription".to_string(),
        kind: "openai".to_string(),
        protocol: "openai".to_string(),
        base_url: "https://api.openai.com/v1".to_string(),
        auth_kind: OAUTH_REFRESH_AUTH_KIND.to_string(),
        credential,
        adapters: BTreeMap::new(),
        timeout_ms: 0,
        enabled: true,
    }
}

fn token(issued_at: u64, expires_at: u64) -> Json {
    object([
        ("access_token", Json::string("a-1")),
        ("refresh_token", Json::string("r-1")),
        ("issued_at", Json::number(issued_at)),
        ("expires_at", Json::number(expires_at)),
    ])
}

const NOW: u64 = 1_000_000;

#[test]
fn hour_long_token_is_left_alone_until_half_its_life_is_gone() {
    let hourly = provider(token(NOW, NOW + 3_600));
    assert!(!needs_refresh(&hourly, NOW + 1));
    assert!(!needs_refresh(&hourly, NOW + 1_700));
    assert!(needs_refresh(&hourly, NOW + 1_900));
}

#[test]
fn multi_day_token_keeps_the_long_margin() {
    let ten_days = provider(token(NOW, NOW + 864_000));
    assert!(!needs_refresh(&ten_days, NOW + 600_000));
    assert!(needs_refresh(
        &ten_days,
        NOW + 864_000 - OAUTH_REFRESH_MARGIN_SECONDS
    ));
}

#[test]
fn anthropic_refresh_is_json_without_a_secret() {
    let anthropic = ProviderConfig {
        kind: "anthropic".to_string(),
        credential: object([
            (
                "token_url",
                Json::string("https://platform.claude.com/v1/oauth/token"),
            ),
            (
                "client_id",
                Json::string("9d1c250a-e61b-44d9-88ed-5944d1962f5e"),
            ),
            ("refresh_token", Json::string("r-1")),
            ("client_secret", Json::string("must-not-be-sent")),
        ]),
        ..provider(Json::Null)
    };
    let (body, content_type) = refresh_request_body(&anthropic, "r-1").unwrap();
    assert_eq!(content_type, "application/json");
    let parsed = Json::parse(body.as_bytes()).unwrap();
    assert_eq!(
        parsed.get("grant_type").and_then(Json::as_str),
        Some("refresh_token")
    );
    assert_eq!(
        parsed.get("refresh_token").and_then(Json::as_str),
        Some("r-1")
    );
    assert!(parsed.get("client_secret").is_none());
}

#[test]
fn openai_refresh_stays_form_encoded_with_secret() {
    let openai = provider(object([
        ("client_id", Json::string("app_x")),
        ("refresh_token", Json::string("r-1")),
        ("client_secret", Json::string("s-1")),
    ]));
    let (body, content_type) = refresh_request_body(&openai, "r-1").unwrap();
    assert_eq!(content_type, "application/x-www-form-urlencoded");
    assert_eq!(
        body,
        "grant_type=refresh_token&refresh_token=r-1&client_id=app_x&client_secret=s-1"
    );
}

#[test]
fn credential_seeded_without_a_lifetime_refreshes_once_and_records_one() {
    let seeded = provider(object([
        ("access_token", Json::string("a-1")),
        ("refresh_token", Json::string("r-1")),
        ("expires_at", Json::number(NOW + 3_600)),
    ]));
    assert!(needs_refresh(&seeded, NOW + 1));

    let mut refreshed = seeded;
    assert!(apply_refreshed_token(
        &mut refreshed,
        RefreshedToken {
            access: "a-2".to_string(),
            refresh: "r-2".to_string(),
            issued_at: NOW + 1,
            expires_at: NOW + 1 + 3_600,
        },
    ));
    assert_eq!(
        refreshed.credential.get("issued_at").and_then(Json::as_u64),
        Some(NOW + 1),
    );
    assert!(!needs_refresh(&refreshed, NOW + 2));
}
