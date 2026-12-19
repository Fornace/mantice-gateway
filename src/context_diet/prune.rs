use super::DietReport;
use crate::*;

const RESULT: &str = "[Mantice: historical tool result stripped for context recovery. Recover from the client transcript or saved artifact; rerun only safe read-only checks, using RTK if available. Never replay mutations or paid jobs.]";
const ASSISTANT: &str = "[Mantice: historical assistant text stripped for context recovery. Consult the original request or saved transcript if available.]";

fn shorter(value: &mut Json, marker: &str) -> bool {
    if value.encode().len() <= marker.len() + 2 {
        return false;
    }
    *value = Json::string(marker);
    true
}

pub(super) fn result(message: &mut Json, key: &str, report: &mut DietReport) {
    if let Some(content) = message.get_mut(key) {
        // Chat tool outputs allow strings. Unknown non-text envelopes are kept.
        if matches!(content, Json::String(_) | Json::Array(_)) && shorter(content, RESULT) {
            report.results_clipped += 1;
        }
    }
}

pub(super) fn responses_user_result(message: &mut Json, report: &mut DietReport) {
    if let Some(content) = message.get_mut("content") {
        let replacement = Json::Array(vec![object([
            ("type", Json::string("input_text")),
            ("text", Json::string(RESULT)),
        ])]);
        if matches!(content, Json::String(_) | Json::Array(_))
            && content.encode().len() > replacement.encode().len()
        {
            *content = replacement;
            report.results_clipped += 1;
        }
    }
}

pub(super) fn anthropic_results(message: &mut Json, report: &mut DietReport) {
    let Some(Json::Array(parts)) = message.get_mut("content") else {
        return;
    };
    for part in parts {
        if part.get("type").and_then(Json::as_str) == Some("tool_result") {
            result(part, "content", report);
        }
    }
}

pub(super) fn assistant(message: &mut Json, report: &mut DietReport) {
    let Json::Object(fields) = message else {
        return;
    };
    for key in ["reasoning_content", "reasoning", "thinking"] {
        if fields.remove(key).is_some() {
            report.reasoning_stripped += 1;
        }
    }
    match fields.get_mut("content") {
        Some(content @ Json::String(_)) => {
            if shorter(content, ASSISTANT) {
                report.assistant_content_stripped += 1;
            }
        }
        Some(Json::Array(parts)) => {
            for part in parts {
                // Keep refusal, signed thinking, tool-use, image and unknown
                // blocks intact. Do not turn an opaque provider item into text.
                if matches!(
                    part.get("type").and_then(Json::as_str),
                    Some("text" | "output_text")
                ) && let Some(text) = part.get_mut("text")
                    && shorter(text, ASSISTANT)
                {
                    report.assistant_content_stripped += 1;
                    if let Json::Object(fields) = part {
                        if fields.get("type").and_then(Json::as_str) == Some("output_text") {
                            fields.insert("annotations".into(), Json::Array(Vec::new()));
                        } else {
                            fields.remove("annotations");
                        }
                        fields.remove("logprobs");
                    }
                }
            }
        }
        _ => {}
    }
}
