use crate::*;

pub(crate) fn prepare_bedrock(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    let messages = canonical_messages(shape, body)?;
    let cache = !batches::context::current().is_some_and(|scope| scope.prefer);
    let mut output = Json::object();
    // System messages map to the Converse `system` array instead of being
    // dropped; a trailing cachePoint there anchors the stable prefix.
    let mut system: Vec<Json> = messages
        .iter()
        .filter(|message| message.role == "system")
        .map(|message| object([("text", Json::string(message.content.clone()))]))
        .collect();
    if !system.is_empty() {
        if cache {
            system.push(cache_point());
        }
        output.insert("system".to_string(), Json::Array(system));
    }
    output.insert(
        "messages".to_string(),
        Json::Array(converse_messages_with_cache(
            messages
                .into_iter()
                .filter(|message| message.role != "system")
                .collect(),
            cache,
        )),
    );
    let mut inference = Json::object();
    if let Some(cap) = requested_output_cap(body) {
        inference.insert("maxTokens".to_string(), Json::number(cap));
    }
    for (source, target) in [
        ("temperature", "temperature"),
        ("top_p", "topP"),
        ("stop", "stopSequences"),
    ] {
        if let Some(value) = body.get(source) {
            let value = if source == "stop" && value.as_str().is_some() {
                Json::Array(vec![value.clone()])
            } else {
                value.clone()
            };
            inference.insert(target.to_string(), value);
        }
    }
    if !inference.is_empty() {
        output.insert("inferenceConfig".to_string(), Json::Object(inference));
    }
    let payload = Json::Object(output).encode().into_bytes();
    let url = format!(
        "{}/model/{}/converse",
        base_url.trim_end_matches('/'),
        url_encode(model)
    );
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    if config.auth_kind == "aws_sigv4" {
        headers.extend(aws_sigv4_headers(config, "POST", &url, &payload)?);
    } else {
        apply_provider_auth(config, &mut headers)?;
    }
    Ok(PreparedRequest {
        url,
        method: "POST".to_string(),
        headers,
        body: payload,
        direct: false,
        legacy_completion_chat_adapter: false,
        provider_shape: "bedrock".to_string(),
        adapter: None,
    })
}

/// One Converse cache breakpoint.
fn cache_point() -> Json {
    object([("cachePoint", object([("type", Json::string("default"))]))])
}

/// Chain semantics: a full-history replay appends two messages per turn, so
/// breakpoints at len-3 and len-1 make this turn's write boundary next turn's
/// read boundary. The pair plus the trailing system entry keeps the budget at
/// three cachePoints.
fn converse_messages_with_cache(messages: Vec<CanonicalMessage>, cache: bool) -> Vec<Json> {
    let len = messages.len();
    messages
        .into_iter()
        .enumerate()
        .map(|(index, message)| {
            let mut content = vec![object([("text", Json::string(message.content))])];
            if cache && (index + 3 == len || index + 1 == len) {
                content.push(cache_point());
            }
            object([
                ("role", Json::string(message.role)),
                ("content", Json::Array(content)),
            ])
        })
        .collect()
}

pub(crate) fn aws_sigv4_headers(
    config: &ProviderConfig,
    method: &str,
    url: &str,
    body: &[u8],
) -> Result<Vec<(String, String)>, String> {
    aws_sigv4_headers_for_service(config, method, url, body, "bedrock", "application/json")
}

/// Sign the real AWS service and canonical query, including S3 object listing.
pub(crate) fn aws_sigv4_headers_for_service(
    config: &ProviderConfig,
    method: &str,
    url: &str,
    body: &[u8],
    service: &str,
    content_type: &str,
) -> Result<Vec<(String, String)>, String> {
    let access_key =
        credential_string(&config.credential, "access_key_id").ok_or("missing AWS access key")?;
    let secret_key = credential_string(&config.credential, "secret_access_key")
        .ok_or("missing AWS secret key")?;
    let region =
        credential_string(&config.credential, "region").unwrap_or_else(|| "us-east-1".to_string());
    let (host, path_and_query) = split_http_url(url)?;
    let (path, query) = path_and_query
        .split_once('?')
        .unwrap_or((&path_and_query, ""));
    let mut query: Vec<_> = query
        .split('&')
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            (key, value)
        })
        .collect();
    query.sort_unstable();
    let canonical_query = query
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    let (date_stamp, amz_date) = utc_timestamp();
    let payload_hash = sha256_hex(body);
    let session_token = credential_string(&config.credential, "session_token");
    let mut canonical_headers = format!(
        "content-type:{content_type}\nhost:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n"
    );
    let mut signed_headers = "content-type;host;x-amz-content-sha256;x-amz-date".to_string();
    if let Some(token) = &session_token {
        canonical_headers.push_str(&format!("x-amz-security-token:{token}\n"));
        signed_headers.push_str(";x-amz-security-token");
    }
    let canonical_path = if service == "s3" {
        path.to_string()
    } else {
        // SigV4 for Bedrock canonicalizes each URI segment again, preserving
        // '/' delimiters. S3 signs its already-encoded object path verbatim.
        path.split('/')
            .map(url_encode)
            .collect::<Vec<_>>()
            .join("/")
    };
    let canonical_request = format!(
        "{method}\n{canonical_path}\n{canonical_query}\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
    );
    let scope = format!("{date_stamp}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        sha256_hex(canonical_request.as_bytes())
    );
    let date_key = hmac_sha256(
        format!("AWS4{secret_key}").as_bytes(),
        date_stamp.as_bytes(),
    );
    let region_key = hmac_sha256(&date_key, region.as_bytes());
    let service_key = hmac_sha256(&region_key, service.as_bytes());
    let signing_key = hmac_sha256(&service_key, b"aws4_request");
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={}",
        hex_encode(&hmac_sha256(&signing_key, string_to_sign.as_bytes()))
    );
    let mut headers = vec![
        ("Host".to_string(), host),
        ("X-Amz-Content-Sha256".to_string(), payload_hash),
        ("X-Amz-Date".to_string(), amz_date),
        ("Authorization".to_string(), authorization),
    ];
    if let Some(token) = session_token {
        headers.push(("X-Amz-Security-Token".to_string(), token));
    }
    Ok(headers)
}

pub(crate) fn split_http_url(url: &str) -> Result<(String, String), String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .ok_or("provider URL must use HTTP(S)")?;
    Ok(if let Some((host, path)) = rest.split_once('/') {
        (host.to_string(), format!("/{path}"))
    } else {
        (rest.to_string(), "/".to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn provider() -> ProviderConfig {
        ProviderConfig {
            plugin_id: None,
            owner: None,
            id: "bedrock".into(),
            name: "Bedrock".into(),
            kind: "bedrock".into(),
            protocol: "bedrock".into(),
            base_url: "https://bedrock-runtime.us-east-1.amazonaws.com".into(),
            auth_kind: "none".into(),
            credential: Json::Null,
            adapters: BTreeMap::new(),
            timeout_ms: 30_000,
            enabled: true,
        }
    }

    fn message(role: &str, content: &str) -> Json {
        object([
            ("role", Json::string(role)),
            ("content", Json::string(content)),
        ])
    }

    fn wire(body: &Json) -> Json {
        let prepared = prepare_bedrock(
            &provider(),
            ClientShape::OpenAiChat,
            "anthropic.claude-test",
            body,
        )
        .expect("prepares");
        Json::parse(&prepared.body).expect("wire json")
    }

    fn cache_points(content: &Json) -> usize {
        content
            .get("content")
            .and_then(Json::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|block| block.get("cachePoint").is_some())
                    .count()
            })
            .unwrap_or(0)
    }

    #[test]
    fn system_messages_map_to_the_converse_system_array() {
        let body = object([(
            "messages",
            Json::Array(vec![
                message("system", "you are careful"),
                message("user", "hello"),
                message("assistant", "hi"),
            ]),
        )]);
        let wire = wire(&body);
        let system = wire.get("system").and_then(Json::as_array).unwrap();
        assert_eq!(
            system[0].get("text").and_then(Json::as_str),
            Some("you are careful")
        );
        assert_eq!(system.len(), 2);
        assert!(system[1].get("cachePoint").is_some());
        assert_eq!(
            wire.get("messages").and_then(Json::as_array).unwrap().len(),
            2
        );
    }

    #[test]
    fn cache_breakpoints_sit_at_len3_and_len1() {
        let body = object([(
            "messages",
            Json::Array(vec![
                message("system", "rules"),
                message("user", "one"),
                message("assistant", "two"),
                message("user", "three"),
                message("assistant", "four"),
            ]),
        )]);
        let wire = wire(&body);
        let messages = wire.get("messages").and_then(Json::as_array).unwrap();
        assert_eq!(messages.len(), 4);
        // len-3 and len-1 of the four converse messages: indexes 1 and 3.
        let breakpoints: Vec<usize> = messages
            .iter()
            .enumerate()
            .filter(|(_, message)| cache_points(message) > 0)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(breakpoints, vec![1, 3]);
        // Three cachePoints in total: the pair above plus the system entry.
        let system_points = wire
            .get("system")
            .and_then(Json::as_array)
            .map(|blocks| {
                blocks
                    .iter()
                    .filter(|block| block.get("cachePoint").is_some())
                    .count()
            })
            .unwrap_or(0);
        let total = system_points + messages.iter().map(cache_points).sum::<usize>();
        assert_eq!(total, 3);
    }

    #[test]
    fn short_conversations_place_breakpoints_on_existing_messages_only() {
        let single = wire(&object([(
            "messages",
            Json::Array(vec![message("user", "only")]),
        )]));
        let messages = single.get("messages").and_then(Json::as_array).unwrap();
        assert_eq!(cache_points(&messages[0]), 1);
        assert!(single.get("system").is_none());
        let pair = wire(&object([(
            "messages",
            Json::Array(vec![message("user", "one"), message("assistant", "two")]),
        )]));
        let messages = pair.get("messages").and_then(Json::as_array).unwrap();
        assert_eq!(cache_points(&messages[0]), 0);
        assert_eq!(cache_points(&messages[1]), 1);
    }
}
