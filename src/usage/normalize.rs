use crate::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct NormalizedUsage {
    pub(crate) input_tokens: u64,
    /// Input tokens the upstream served from its prompt cache. Billed at the
    /// deployment's cached-input rate; always a subset of `input_tokens`.
    pub(crate) cached_input_tokens: u64,
    pub(crate) output_tokens: u64,
}
pub(crate) fn normalized_usage(
    body: &[u8],
    content_type: &str,
    fallback_input_tokens: u64,
) -> NormalizedUsage {
    let mut usage: Option<NormalizedUsage> = None;
    visit_responses(body, content_type, |value| {
        if let Some(current) = usage_from_json(value) {
            let previous = usage.unwrap_or_default();
            usage = Some(NormalizedUsage {
                input_tokens: previous.input_tokens.max(current.input_tokens),
                cached_input_tokens: previous
                    .cached_input_tokens
                    .max(current.cached_input_tokens),
                output_tokens: previous.output_tokens.max(current.output_tokens),
            });
        }
    });
    usage.unwrap_or_else(|| NormalizedUsage {
        input_tokens: fallback_input_tokens,
        cached_input_tokens: 0,
        output_tokens: estimate_tokens(body),
    })
}

pub(crate) fn visit_responses(body: &[u8], content_type: &str, mut visit: impl FnMut(&Json)) {
    if let Ok(value) = Json::parse(body) {
        visit(&value);
        return;
    }
    if content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
        || body.starts_with(b"data:")
    {
        for frame in crate::sse::Frames::new().push(body) {
            let Ok(block) = std::str::from_utf8(&frame) else {
                continue;
            };
            let Some(data) = crate::sse::payload(block) else {
                continue;
            };
            if let Ok(value) = Json::parse(data.as_bytes()) {
                visit(&value);
            }
        }
    }
}

pub(crate) fn usage_object(value: &Json) -> Option<&Json> {
    value
        .get("usage")
        .or_else(|| value.get("usageMetadata"))
        .or_else(|| {
            value
                .get("message")
                .and_then(|message| message.get("usage"))
        })
        .or_else(|| {
            value.get("response").and_then(|response| {
                response
                    .get("usage")
                    .or_else(|| response.get("usageMetadata"))
            })
        })
}

pub(crate) fn usage_from_json(value: &Json) -> Option<NormalizedUsage> {
    let usage = usage_object(value)?;
    let input_tokens = json_u64_any(
        usage,
        &[
            "prompt_tokens",
            "input_tokens",
            "promptTokenCount",
            "inputTokens",
        ],
    );
    let output_tokens = json_u64_any(
        usage,
        &[
            "completion_tokens",
            "output_tokens",
            "candidatesTokenCount",
            "outputTokens",
        ],
    );
    let total_tokens = json_u64_any(usage, &["total_tokens", "totalTokenCount", "totalTokens"]);
    // DeepSeek reports the cached subset and the uncached remainder as
    // separate fields; prompt_tokens may be absent (input = hit + miss).
    let deepseek_cache = if usage.get("prompt_cache_hit_tokens").is_some()
        || usage.get("prompt_cache_miss_tokens").is_some()
    {
        let hit = usage
            .get("prompt_cache_hit_tokens")
            .and_then(Json::as_u64)
            .unwrap_or(0);
        let miss = usage
            .get("prompt_cache_miss_tokens")
            .and_then(Json::as_u64)
            .unwrap_or(0);
        Some((hit.saturating_add(miss), hit))
    } else {
        None
    };
    (input_tokens.is_some()
        || output_tokens.is_some()
        || total_tokens.is_some()
        || deepseek_cache.is_some())
    .then(|| {
        let input_tokens =
            input_tokens.unwrap_or_else(|| deepseek_cache.map(|(total, _)| total).unwrap_or(0));
        // Anthropic reports uncached input alone; cache reads and cache writes
        // are separate fields that also consume the context and are billed.
        let (mut input_tokens, cached_input_tokens) =
            if usage.get("cache_read_input_tokens").is_some()
                || usage.get("cache_creation_input_tokens").is_some()
            {
                let cache_read = usage
                    .get("cache_read_input_tokens")
                    .and_then(Json::as_u64)
                    .unwrap_or(0);
                let cache_creation = usage
                    .get("cache_creation_input_tokens")
                    .and_then(Json::as_u64)
                    .unwrap_or(0);
                (
                    input_tokens
                        .saturating_add(cache_read)
                        .saturating_add(cache_creation),
                    cache_read,
                )
            } else if let Some((_, cached)) = deepseek_cache {
                (input_tokens, cached)
            } else {
                (input_tokens, cached_input_tokens_from_details(usage))
            };
        input_tokens = input_tokens.max(cached_input_tokens);
        NormalizedUsage {
            input_tokens,
            cached_input_tokens,
            output_tokens: output_tokens
                .map(|output| {
                    output.saturating_add(
                        usage
                            .get("thoughtsTokenCount")
                            .and_then(Json::as_u64)
                            .unwrap_or(0),
                    )
                })
                .unwrap_or_else(|| total_tokens.unwrap_or(0).saturating_sub(input_tokens)),
        }
    })
}

/// OpenAI chat (`prompt_tokens_details`), OpenAI Responses
/// (`input_tokens_details`) and Gemini (`cachedContentTokenCount`) all report
/// the cached subset of an already-total input count in a nested detail object.
fn cached_input_tokens_from_details(usage: &Json) -> u64 {
    if let Some(cache) = usage.get("cacheReadInputTokens").and_then(Json::as_u64) {
        return cache;
    }
    for container in [
        usage.get("prompt_tokens_details"),
        usage.get("input_tokens_details"),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(cached) = container.get("cached_tokens").and_then(Json::as_u64) {
            return cached;
        }
    }
    usage
        .get("cachedContentTokenCount")
        .and_then(Json::as_u64)
        .unwrap_or(0)
}

/// Cache-write tokens the upstream reported (Anthropic
/// cache_creation_input_tokens, DeepSeek prompt_cache_miss_tokens).
/// Informational accounting metadata only: the three-rate cost model has
/// no separate cache-write price.
pub(crate) fn cache_write_tokens(body: &[u8], content_type: &str) -> u64 {
    let mut write = 0;
    visit_responses(body, content_type, |value| {
        let Some(usage) = usage_object(value) else {
            return;
        };
        let creation = usage
            .get("cache_creation_input_tokens")
            .and_then(Json::as_u64)
            .or_else(|| usage.get("prompt_cache_miss_tokens").and_then(Json::as_u64));
        if let Some(creation) = creation {
            write = write.max(creation);
        }
    });
    write
}

pub(crate) fn usage_cost(
    usage: NormalizedUsage,
    input_price: f64,
    cached_input_price: f64,
    output_price: f64,
) -> f64 {
    let uncached = usage.input_tokens.saturating_sub(usage.cached_input_tokens) as f64;
    round_usd(
        uncached * input_price
            + usage.cached_input_tokens as f64 * cached_input_price
            + usage.output_tokens as f64 * output_price,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepseek_hit_and_miss_replace_absent_prompt_tokens() {
        let value = object([(
            "usage",
            object([
                ("prompt_cache_hit_tokens", Json::number(18)),
                ("prompt_cache_miss_tokens", Json::number(7)),
                ("completion_tokens", Json::number(5)),
            ]),
        )]);
        let usage = usage_from_json(&value).expect("usage");
        assert_eq!(usage.input_tokens, 25);
        assert_eq!(usage.cached_input_tokens, 18);
        assert_eq!(usage.output_tokens, 5);
    }

    #[test]
    fn deepseek_hit_with_reported_prompt_tokens_keeps_the_total() {
        let value = object([(
            "usage",
            object([
                ("prompt_tokens", Json::number(40)),
                ("prompt_cache_hit_tokens", Json::number(31)),
                ("prompt_cache_miss_tokens", Json::number(9)),
            ]),
        )]);
        let usage = usage_from_json(&value).expect("usage");
        assert_eq!(usage.input_tokens, 40);
        assert_eq!(usage.cached_input_tokens, 31);
    }

    #[test]
    fn deepseek_cache_only_usage_and_reported_input_total() {
        let cache_only = Json::parse(br#"{"usage":{"prompt_cache_miss_tokens":7}}"#).unwrap();
        assert_eq!(usage_from_json(&cache_only).unwrap().input_tokens, 7);
        let input = Json::parse(br#"{"usage":{"prompt_tokens":40,"prompt_cache_hit_tokens":10,"prompt_cache_miss_tokens":80}}"#).unwrap();
        let usage = usage_from_json(&input).unwrap();
        assert_eq!(usage.input_tokens, 40);
        assert_eq!(usage.cached_input_tokens, 10);
    }

    #[test]
    fn cache_write_tokens_carry_anthropic_and_deepseek_fields() {
        let anthropic = object([(
            "usage",
            object([
                ("input_tokens", Json::number(10)),
                ("cache_read_input_tokens", Json::number(4)),
                ("cache_creation_input_tokens", Json::number(1200)),
            ]),
        )]);
        assert_eq!(
            cache_write_tokens(anthropic.encode().as_bytes(), "application/json"),
            1200
        );
        let deepseek = b"data: {\"usage\":{\"prompt_tokens\":25,\"prompt_cache_hit_tokens\":18,\"prompt_cache_miss_tokens\":7}}\n\n";
        assert_eq!(cache_write_tokens(deepseek, "text/event-stream"), 7);
        assert_eq!(cache_write_tokens(b"{}", "application/json"), 0);
    }
}
