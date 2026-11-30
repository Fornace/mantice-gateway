use crate::*;
pub(crate) fn explicit_session_key(request: &HttpRequest, body: Option<&Json>) -> Option<String> {
    for (name, value) in &request.headers {
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "x-session-id"
                | "x-conversation-id"
                | "x-agent-session"
                | "x-session-affinity"
                | "x-thread-id"
                | "x-mantice-session"
                | "x-mantice-session-id"
                | "x-client-session-id"
                | "x-prompt-cache-key"
                | "session-id"
                | "session_id"
                | "conversation-id"
                | "thread-id"
                | "prompt-cache-key"
                | "prompt_cache_key"
        ) && !value.trim().is_empty()
        {
            return Some(value.trim().to_string());
        }
    }
    let values = body?.as_object()?;
    if let Some(s) = [
        "prompt_cache_key",
        "session_id",
        "conversation_id",
        "thread_id",
    ]
    .into_iter()
    .find_map(|key| {
        values
            .get(key)
            .and_then(Json::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    }) {
        return Some(s);
    }
    if let Some(metadata) = values.get("metadata").and_then(Json::as_object) {
        if let Some(s) = [
            "session_id",
            "conversation_id",
            "thread_id",
            "prompt_cache_key",
        ]
        .into_iter()
        .find_map(|key| {
            metadata
                .get(key)
                .and_then(Json::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        }) {
            return Some(s);
        }
    }
    None
}

pub(crate) fn conversation_anchor(body: Option<&Json>) -> Option<String> {
    let values = body?.as_object()?;
    let message_array = values
        .get("messages")
        .or_else(|| values.get("input"))
        .and_then(Json::as_array);
    if let Some(messages) = message_array {
        let mut stable = Vec::new();
        for message in messages {
            let role = message.get("role").and_then(Json::as_str);
            if matches!(role, Some("system" | "developer")) {
                stable.push(message.clone());
            } else if matches!(role, Some("user")) || message.as_str().is_some() || role.is_none() {
                stable.push(message.clone());
                break;
            }
        }
        if !stable.is_empty() {
            return Some(
                object([
                    (
                        "instructions",
                        values.get("instructions").cloned().unwrap_or(Json::Null),
                    ),
                    ("messages", Json::Array(stable)),
                    ("tools", values.get("tools").cloned().unwrap_or(Json::Null)),
                ])
                .encode(),
            );
        }
    }
    if let Some(prompt) = values.get("prompt") {
        return Some(prompt.encode());
    }
    if let Some(input) = values.get("input").and_then(Json::as_str) {
        return Some(Json::string(input).encode());
    }
    None
}

pub(crate) fn session_affinity_key(
    request: &HttpRequest,
    body: Option<&Json>,
    token_hash: Option<&str>,
    requested_model: &str,
) -> Option<String> {
    let (kind, anchor) = explicit_session_key(request, body)
        .map(|value| ("explicit", value))
        .or_else(|| conversation_anchor(body).map(|value| ("content", value)))?;
    let identity = object([
        ("version", Json::string("mantice-cache-affinity-v2")),
        ("model", Json::string(requested_model)),
        ("token", Json::string(token_hash.unwrap_or("unattributed"))),
        ("kind", Json::string(kind)),
        ("anchor", Json::string(anchor)),
    ]);
    Some(sha256_hex(identity.encode().as_bytes()))
}

pub(crate) fn sticky_routing_hash(session_key: Option<&str>, state: &AppState) -> u64 {
    session_key
        .map(|key| fnv1a_hash(key.as_bytes()))
        .unwrap_or_else(|| state.request_sequence.fetch_add(1, Ordering::Relaxed))
}

pub fn fnv1a_hash(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_req(headers: Vec<(&str, &str)>) -> HttpRequest {
        HttpRequest {
            method: "POST".into(),
            path: "/v1/responses".into(),
            headers: headers
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: Vec::new(),
        }
    }

    #[test]
    fn explicit_session_header_is_stable_across_changing_body() {
        let req1 = http_req(vec![("x-session-id", "session-astra-1")]);
        let body1 = Json::parse(
            br#"{"model":"chat","input":[{"role":"developer","content":"inst"},{"role":"user","content":"turn 1"}]}"#,
        )
        .unwrap();
        let key1 = session_affinity_key(&req1, Some(&body1), Some("tok"), "chat").unwrap();

        let req2 = http_req(vec![("x-session-id", "session-astra-1")]);
        let body2 = Json::parse(
            br#"{"model":"chat","input":[{"role":"developer","content":"inst"},{"role":"user","content":"turn 1"},{"role":"assistant","content":"ans 1"},{"role":"user","content":"turn 2"}]}"#,
        )
        .unwrap();
        let key2 = session_affinity_key(&req2, Some(&body2), Some("tok"), "chat").unwrap();

        assert_eq!(key1, key2);

        let req_diff = http_req(vec![("x-session-id", "session-astra-2")]);
        let key_diff = session_affinity_key(&req_diff, Some(&body2), Some("tok"), "chat").unwrap();
        assert_ne!(key1, key_diff);
    }

    #[test]
    fn responses_api_input_array_anchor_is_stable_across_turns() {
        let req = http_req(vec![]);
        let body1 = Json::parse(
            br#"{"model":"chat","input":[{"role":"developer","content":"sys prompt"},{"role":"user","content":"hello world"}]}"#,
        )
        .unwrap();
        let key1 = session_affinity_key(&req, Some(&body1), Some("tok"), "chat").unwrap();

        let body2 = Json::parse(
            br#"{"model":"chat","input":[{"role":"developer","content":"sys prompt"},{"role":"user","content":"hello world"},{"role":"assistant","content":"hello back"},{"role":"user","content":"next question"}]}"#,
        )
        .unwrap();
        let key2 = session_affinity_key(&req, Some(&body2), Some("tok"), "chat").unwrap();

        assert_eq!(key1, key2);
    }

    #[test]
    fn chat_completions_messages_anchor_is_stable_across_turns() {
        let req = http_req(vec![]);
        let body1 = Json::parse(
            br#"{"model":"chat","messages":[{"role":"system","content":"sys"},{"role":"user","content":"first"}]}"#,
        )
        .unwrap();
        let key1 = session_affinity_key(&req, Some(&body1), Some("tok"), "chat").unwrap();

        let body2 = Json::parse(
            br#"{"model":"chat","messages":[{"role":"system","content":"sys"},{"role":"user","content":"first"},{"role":"assistant","content":"reply"},{"role":"user","content":"second"}]}"#,
        )
        .unwrap();
        let key2 = session_affinity_key(&req, Some(&body2), Some("tok"), "chat").unwrap();

        assert_eq!(key1, key2);
    }
}
