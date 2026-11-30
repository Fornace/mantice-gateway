//! Avoid materializing JSON when the configured adapter cannot change it.
use super::*;

pub(crate) fn adapt_request_body(body: &mut Vec<u8>, adapter: &CompiledAdapter, api: &str) -> bool {
    if adapter.request.text_content == TextContentMode::Preserve && adapter.request.rules.is_empty()
    {
        return false;
    }
    let Ok(mut value) = Json::parse(body) else {
        return false;
    };
    if !adapt_request(&mut value, adapter, api) {
        return false;
    }
    *body = value.encode().into_bytes();
    true
}
