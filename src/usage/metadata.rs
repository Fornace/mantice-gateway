use crate::*;

pub(crate) struct UsageMetadata {
    pub(crate) batch_id: String,
    pub(crate) custom_id: String,
    pub(crate) pricing_tier: String,
    pub(crate) reasoning_tokens: Option<u64>,
    pub(crate) reasoning: Json,
    pub(crate) accounting: Json,
}
impl Default for UsageMetadata {
    fn default() -> Self {
        Self {
            batch_id: String::new(),
            custom_id: String::new(),
            pricing_tier: "on_demand".into(),
            reasoning_tokens: None,
            reasoning: Json::Null,
            accounting: object([
                ("charge_status", Json::string("unknown")),
                ("charge_usd", Json::Null),
                ("record_kind", Json::string("request_summary")),
            ]),
        }
    }
}
impl UsageMetadata {
    pub(crate) fn for_response(
        reasoning: Json,
        body: &[u8],
        content_type: &str,
        deployment: &DeploymentConfig,
    ) -> Self {
        let mut result = Self {
            reasoning,
            ..Self::default()
        };
        result.pricing_tier = batches::context::sync_prices(deployment).1.into();
        if let Some(scope) = batches::context::current() {
            result.batch_id = scope.batch;
            result.custom_id = scope.custom_id;
        }
        crate::usage::visit_responses(body, content_type, |value| {
            let value = value.get("response").unwrap_or(value);
            let usage = value.get("usage").or_else(|| value.get("usageMetadata"));
            if let Some(usage) = usage {
                let count = usage
                    .get("thoughtsTokenCount")
                    .and_then(Json::as_u64)
                    .or_else(|| {
                        usage
                            .get("completion_tokens_details")?
                            .get("reasoning_tokens")?
                            .as_u64()
                    })
                    .or_else(|| {
                        usage
                            .get("output_tokens_details")?
                            .get("reasoning_tokens")?
                            .as_u64()
                    });
                if let Some(count) = count {
                    result.reasoning_tokens = Some(count);
                }
            }
        });
        result
    }
}
