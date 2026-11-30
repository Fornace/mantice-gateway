//! Last-resort, mechanical context recovery. Never triggered by a policy refusal.
//! Reduce the wire copy, not the client's transcript. Preserve instructions,
//! human user content and the latest two user-led rounds. No summarizer call.

use crate::*;

mod history;
mod prune;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct DietReport {
    pub(crate) tokens_before: u64,
    pub(crate) tokens_after: u64,
    pub(crate) reasoning_stripped: u64,
    pub(crate) results_clipped: u64,
    pub(crate) assistant_content_stripped: u64,
    pub(crate) tool_pairs_removed: u64,
}

impl DietReport {
    pub(crate) fn header_value(&self) -> String {
        format!(
            "tokens_before={};tokens_after={};reasoning_stripped={};\
results_clipped={};assistant_content_stripped={};tool_pairs_removed={}",
            self.tokens_before,
            self.tokens_after,
            self.reasoning_stripped,
            self.results_clipped,
            self.assistant_content_stripped,
            self.tool_pairs_removed
        )
    }
}

fn body_tokens(body: &Json) -> u64 {
    estimate_tokens(body.encode().as_bytes())
}

/// Called only with an existing route observation. Estimates are diagnostics,
/// not a promise that a particular provider tokenizer will accept the result.
pub(crate) fn fit_input(body: &mut Json, limit: u64, _reserve: u64) -> Option<DietReport> {
    if body_tokens(body) <= limit {
        return None;
    }
    reduce(body)
}

fn reduce(body: &mut Json) -> Option<DietReport> {
    if body.get("messages").is_some() && body.get("input").is_some() {
        return None;
    }
    let before = body.encode();
    let snapshot = body.clone();
    let mut report = DietReport {
        tokens_before: estimate_tokens(before.as_bytes()),
        ..DietReport::default()
    };
    let key = if body.get("messages").is_some() {
        "messages"
    } else {
        "input"
    };
    let Some(Json::Array(messages)) = body.get_mut(key) else {
        return None;
    };
    history::reduce(messages, key == "input", &mut report);
    let after = body.encode();
    if after.len() >= before.len() {
        *body = snapshot;
        return None;
    }
    report.tokens_after = estimate_tokens(after.as_bytes());
    Some(report)
}

/// One complete, idempotent pass after a context or HTTP byte-size rejection. A second
/// rejection of this same body cannot schedule another repair retry: all
/// eligible history was already reduced, so this returns false. In particular,
/// no success, policy error, ambiguous acceptance, or connection error calls it.
pub(crate) fn shrink_for_retry(body: &mut Option<Json>, group: &str, model: &str) -> bool {
    let Some(current) = body.as_mut() else {
        return false;
    };
    let Some(report) = reduce(current) else {
        return false;
    };
    eprintln!(
        "context diet: group={group} model={model} {}",
        report.header_value()
    );
    true
}
