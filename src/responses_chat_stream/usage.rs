use crate::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct CacheUsage {
    pub(super) input_tokens: u64,
    pub(super) cached_tokens: u64,
    pub(super) cache_write_tokens: u64,
    pub(super) output_tokens: u64,
    pub(super) reasoning_tokens: Option<u64>,
}

pub(super) fn from_responses_usage(usage: &Json) -> CacheUsage {
    let details = usage.get("input_tokens_details");
    CacheUsage {
        input_tokens: usage
            .get("input_tokens")
            .and_then(Json::as_u64)
            .unwrap_or(0),
        cached_tokens: detail(details, "cached_tokens"),
        cache_write_tokens: detail(details, "cache_write_tokens"),
        output_tokens: usage
            .get("output_tokens")
            .and_then(Json::as_u64)
            .unwrap_or(0),
        reasoning_tokens: usage
            .get("output_tokens_details")
            .and_then(|details| details.get("reasoning_tokens"))
            .and_then(Json::as_u64),
    }
}

pub(super) fn chat_details(usage: &CacheUsage) -> Json {
    object([
        ("cached_tokens", Json::number(usage.cached_tokens)),
        ("cache_write_tokens", Json::number(usage.cache_write_tokens)),
    ])
}

pub(super) fn chat_output_details(usage: &CacheUsage) -> Json {
    match usage.reasoning_tokens {
        Some(count) => object([("reasoning_tokens", Json::number(count))]),
        None => Json::Null,
    }
}

fn detail(details: Option<&Json>, key: &str) -> u64 {
    details
        .and_then(|value| value.get(key))
        .and_then(Json::as_u64)
        .unwrap_or(0)
}
