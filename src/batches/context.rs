//! Trusted worker context. Public request bodies cannot assign a batch identity.
use crate::*;
use std::cell::RefCell;

#[derive(Clone)]
pub(crate) struct Context {
    pub(crate) batch: String,
    pub(crate) custom_id: String,
    pub(crate) prefer: bool,
    pub(crate) expires_at: u64,
}
thread_local! {
    static CURRENT: RefCell<Option<Context>> = const { RefCell::new(None) };
    static DEFERRED: RefCell<Option<(Candidate, PreparedRequest)>> = const { RefCell::new(None) };
}
pub(crate) struct Guard(Option<Context>, Option<(Candidate, PreparedRequest)>);
impl Drop for Guard {
    fn drop(&mut self) {
        CURRENT.with(|current| {
            current.replace(self.0.take());
        });
        DEFERRED.with(|deferred| {
            deferred.replace(self.1.take());
        });
    }
}
pub(crate) fn enter(batch: &str, custom_id: &str, prefer: bool, expires_at: u64) -> Guard {
    Guard(
        CURRENT.with(|current| {
            current.replace(Some(Context {
                batch: batch.into(),
                custom_id: custom_id.into(),
                prefer,
                expires_at,
            }))
        }),
        DEFERRED.with(|deferred| deferred.take()),
    )
}
pub(crate) fn defer(candidate: Candidate, prepared: PreparedRequest) {
    DEFERRED.with(|deferred| {
        deferred.replace(Some((candidate, prepared)));
    });
}
pub(crate) fn take_deferred() -> Option<(Candidate, PreparedRequest)> {
    DEFERRED.with(|deferred| deferred.take())
}
pub(crate) fn current() -> Option<Context> {
    CURRENT.with(|current| current.borrow().clone())
}
pub(crate) fn plans(d: &DeploymentConfig) -> bool {
    d.input_cost_per_token == 0.0
        && d.cached_input_cost_per_token == 0.0
        && d.output_cost_per_token == 0.0
}
pub(crate) fn native_kind(candidate: &Candidate) -> Option<&'static str> {
    let config = candidate
        .provider
        .config
        .read()
        .expect("provider config lock");
    if plugin::active_plugin().allows_native_batch(&config) == Some(false) {
        return None;
    }
    match config.kind.as_str() {
        "gemini" => Some("gemini"),
        "anthropic" if !anthropic_oauth_credential(&config) => Some("anthropic"),
        "bedrock" => Some("bedrock"),
        "openai" => {
            // Protocol configuration wins for custom compatible providers.
            // Existing registered provider IDs retain their native transport.
            if credential_string(&config.credential, "batch_api").as_deref() == Some("openai")
                || matches!(config.id.as_str(), "openai-ondemand" | "dashscope-main")
            {
                Some("openai")
            } else {
                None
            }
        }
        _ => None,
    }
}
pub(crate) fn native_route(candidate: &Candidate) -> bool {
    native_kind(candidate).is_some()
}
pub(crate) fn rank(plan: &mut CandidatePlan) {
    let Some(scope) = current().filter(|scope| scope.prefer) else {
        return;
    };
    // Stable sort preserves the normal plan's order within each billing tier.
    plan.candidates.sort_by_key(|candidate| {
        let d = &candidate.deployment.config;
        if plans(d) {
            0
        } else if native_route(candidate)
            || d.idle_hours
                .as_ref()
                .is_some_and(|hours| hours.next_at(unix_seconds()) < scope.expires_at)
        {
            1
        } else {
            2
        }
    });
}
pub(crate) fn sync_prices(d: &DeploymentConfig) -> (TokenPrices, &'static str) {
    if plans(d) {
        return (
            TokenPrices {
                input: 0.0,
                cached_input: 0.0,
                output: 0.0,
            },
            "plans",
        );
    }
    if current().is_some()
        && let Some(idle) = &d.idle_hours
        && idle.active(unix_seconds())
    {
        return (idle.prices, "idle_hours");
    }
    (
        TokenPrices {
            input: d.input_cost_per_token,
            cached_input: d.cached_input_cost_per_token,
            output: d.output_cost_per_token,
        },
        "on_demand",
    )
}
