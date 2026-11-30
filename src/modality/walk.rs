//! One definition of "where the content parts live", for both protocols.
//!
//! `request_has_non_text_parts` used to carry its own copy of this traversal.
//! Detection, bridging and rewriting have to agree exactly on which parts count
//! — a part the detector sees but the rewriter misses would be uploaded after
//! the gateway reported it replaced — so they all walk through here.
//!
//! Two traversals rather than one generic over mutability: the read-only side
//! runs on every request that carries content, and these bodies hold megabytes
//! of base64, so it must not clone to borrow.

use crate::*;

/// Which member of a Responses `input` item holds content, if any. Tool-call
/// arguments and opaque reasoning state are not content parts.
fn input_item_key(item: &Json) -> Option<&'static str> {
    match item.get("type").and_then(Json::as_str) {
        None | Some("message") => Some("content"),
        Some("function_call_output" | "custom_tool_call_output") => Some("output"),
        _ => None,
    }
}

fn visit_slot(slot: &Json, visit: &mut impl FnMut(&Json)) {
    match slot {
        // A bare string is text; nothing to classify.
        Json::String(_) | Json::Null => {}
        Json::Array(parts) => parts.iter().for_each(&mut *visit),
        part => visit(part),
    }
}

fn visit_slot_mut(slot: &mut Json, visit: &mut impl FnMut(&mut Json)) {
    match slot {
        Json::String(_) | Json::Null => {}
        Json::Array(parts) => parts.iter_mut().for_each(&mut *visit),
        part => visit(part),
    }
}

/// Visit every content part, in wire order.
pub(crate) fn each_part(body: &Json, mut visit: impl FnMut(&Json)) {
    if let Some(Json::Array(messages)) = body.get("messages") {
        for message in messages {
            if let Some(content) = message.get("content") {
                visit_slot(content, &mut visit);
            }
        }
    }
    if let Some(Json::Array(items)) = body.get("input") {
        for item in items {
            if let Some(key) = input_item_key(item)
                && let Some(content) = item.get(key)
            {
                visit_slot(content, &mut visit);
            }
        }
    }
}

/// The same parts, with a mutable borrow, so a part can be replaced in place.
pub(crate) fn each_part_mut(body: &mut Json, mut visit: impl FnMut(&mut Json)) {
    if let Some(Json::Array(messages)) = body.get_mut("messages") {
        for message in messages {
            if let Some(content) = message.get_mut("content") {
                visit_slot_mut(content, &mut visit);
            }
        }
    }
    if let Some(Json::Array(items)) = body.get_mut("input") {
        for item in items {
            let Some(key) = input_item_key(item) else {
                continue;
            };
            if let Some(content) = item.get_mut(key) {
                visit_slot_mut(content, &mut visit);
            }
        }
    }
}
