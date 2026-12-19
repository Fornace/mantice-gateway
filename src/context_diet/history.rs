use super::{DietReport, prune};
use crate::*;

fn role(value: &Json) -> &str {
    value.get("role").and_then(Json::as_str).unwrap_or("")
}

fn kind(value: &Json) -> &str {
    value.get("type").and_then(Json::as_str).unwrap_or("")
}

fn user_parts_with_image(value: &Json) -> Option<&[Json]> {
    if role(value) != "user" {
        return None;
    }
    let parts = value.get("content").and_then(Json::as_array)?;
    let has_image = parts.iter().any(|part| {
        matches!(
            part.get("type").and_then(Json::as_str),
            Some("image_url" | "input_image" | "image")
        )
    });
    has_image.then_some(parts)
}

fn first_text_part(parts: &[Json]) -> Option<&str> {
    parts.first().and_then(|part| {
        matches!(
            part.get("type").and_then(Json::as_str),
            Some("text" | "input_text")
        )
        .then(|| part.get("text").and_then(Json::as_str))
        .flatten()
    })
}

/// Pi emits image-bearing historical tool results as this exact synthetic user
/// envelope because OpenAI chat/responses lack inline tool image roles. It is
/// not a human turn and may be replaced with the historical-result marker.
fn synthetic_tool_result(value: &Json) -> bool {
    user_parts_with_image(value)
        .and_then(first_text_part)
        .is_some_and(|text| text == "Attached image(s) from tool result:")
}

/// Pi hydrates only currently active media inspections as user envelopes
/// (`Explicit inspection <inspectionId> <assetId>. {...}`). Because they can be
/// anchored at the turn where they opened, they are not human turns for
/// boundary(), AND must never be stripped as historical tool results while live.
fn active_explicit_inspection(value: &Json) -> bool {
    user_parts_with_image(value)
        .and_then(first_text_part)
        .is_some_and(|text| {
            let Some(rest) = text.strip_prefix("Explicit inspection ") else {
                return false;
            };
            let mut words = rest.splitn(3, ' ');
            let (Some(id), Some(asset), Some(tail)) = (words.next(), words.next(), words.next())
            else {
                return false;
            };
            !id.is_empty() && asset.ends_with('.') && tail.starts_with('{')
        })
}

/// Anthropic carries tool results in user-role envelopes, not human turns.
fn human_turn(value: &Json) -> bool {
    if role(value) != "user" || synthetic_tool_result(value) || active_explicit_inspection(value) {
        return false;
    }
    !value
        .get("content")
        .and_then(Json::as_array)
        .is_some_and(|parts| {
            !parts.is_empty() && parts.iter().all(|part| kind(part) == "tool_result")
        })
}

fn boundary(messages: &[Json]) -> usize {
    messages
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, value)| human_turn(value))
        .nth(1)
        .map(|(index, _)| index)
        .unwrap_or(0)
}

/// Drop only complete historical Responses function-call pairs. Keeping both
/// IDs for an unpaired/cross-boundary call is more important than a size win.
fn old_response_pairs(messages: &[Json], end: usize) -> BTreeSet<String> {
    if messages.iter().any(|value| kind(value) == "item_reference") {
        return BTreeSet::new();
    }
    let mut calls: BTreeMap<String, Vec<(usize, bool, bool)>> = BTreeMap::new();
    for (index, value) in messages.iter().enumerate() {
        let output = match kind(value) {
            "function_call" | "custom_tool_call" => false,
            "function_call_output" | "custom_tool_call_output" => true,
            _ => continue,
        };
        if let Some(id) = value.get("call_id").and_then(Json::as_str) {
            calls.entry(id.to_string()).or_default().push((
                index,
                output,
                kind(value).starts_with("custom_"),
            ));
        }
    }
    calls
        .into_iter()
        .filter_map(|(id, entries)| {
            (entries.len() == 2
                && entries[0].0 < end
                && entries[1].0 < end
                && !entries[0].1
                && entries[1].1
                && entries[0].2 == entries[1].2)
                .then_some(id)
        })
        .collect()
}

pub(super) fn reduce(messages: &mut Vec<Json>, responses: bool, report: &mut DietReport) {
    let end = boundary(messages);
    let pairs = if responses {
        old_response_pairs(messages, end)
    } else {
        BTreeSet::new()
    };
    // Reasoning items can be required alongside function calls. Retain opaque
    // state if even one historical call remains; never edit encrypted content.
    let keep_reasoning = messages.iter().any(|item| kind(item) == "item_reference")
        || messages[..end].iter().any(|item| {
            !matches!(kind(item), "" | "message" | "reasoning")
                && !item
                    .get("call_id")
                    .and_then(Json::as_str)
                    .is_some_and(|id| pairs.contains(id))
        });
    report.tool_pairs_removed = pairs.len() as u64;
    let mut index = 0;
    messages.retain_mut(|message| {
        let current = index;
        index += 1;
        if current >= end || matches!(role(message), "system" | "developer") || human_turn(message)
        {
            return true;
        }
        if responses {
            if matches!(
                kind(message),
                "function_call"
                    | "custom_tool_call"
                    | "function_call_output"
                    | "custom_tool_call_output"
            ) && message
                .get("call_id")
                .and_then(Json::as_str)
                .is_some_and(|id| pairs.contains(id))
            {
                return false;
            }
            if kind(message) == "reasoning" && !keep_reasoning {
                report.reasoning_stripped += 1;
                return false;
            }
        }
        match role(message) {
            "assistant" => prune::assistant(message, report),
            "tool" | "function" => prune::result(message, "content", report),
            "user" if synthetic_tool_result(message) => {
                if responses {
                    prune::responses_user_result(message, report);
                } else {
                    prune::result(message, "content", report);
                }
            }
            "user" => prune::anthropic_results(message, report),
            _ => {}
        }
        true
    });
}
