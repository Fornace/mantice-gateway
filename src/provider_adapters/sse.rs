use std::sync::Arc;

use crate::Json;

use super::{CompiledAdapter, StreamAdapter};

pub(super) fn adapt(body: &[u8], adapter: Arc<CompiledAdapter>, api: &str) -> Vec<u8> {
    let mut frames = crate::sse::Frames::new();
    let mut stream = StreamAdapter::new(adapter);
    let mut output = String::new();
    for frame in frames.push(body) {
        let block = String::from_utf8_lossy(&frame);
        if block.is_empty() {
            continue;
        }
        let Some(payload) = crate::sse::payload(&block) else {
            output.push_str(&block);
            output.push_str("\n\n");
            continue;
        };
        let payload = payload.trim();
        let Ok(mut value) = Json::parse(payload.as_bytes()) else {
            output.push_str(&block);
            output.push_str("\n\n");
            continue;
        };
        let result = stream.apply(&mut value, api);
        if result.suppress {
            continue;
        }
        if result.changed {
            let mut replaced = false;
            for line in block.lines() {
                if crate::sse::data_value(line).is_some() {
                    if replaced {
                        continue;
                    }
                    output.push_str("data: ");
                    output.push_str(&value.encode());
                    replaced = true;
                } else {
                    output.push_str(line);
                }
                output.push('\n');
            }
            output.push('\n');
        } else {
            output.push_str(&block);
            output.push_str("\n\n");
        }
    }
    output.into_bytes()
}

pub(super) fn visible_text(body: &[u8]) -> String {
    let mut frames = crate::sse::Frames::new();
    let mut text = String::new();
    for frame in frames.push(body) {
        let Some(payload) = crate::sse::payload(&String::from_utf8_lossy(&frame)) else {
            continue;
        };
        let Ok(value) = Json::parse(payload.trim().as_bytes()) else {
            continue;
        };
        if let Some(content) = value
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("delta"))
            .and_then(|delta| delta.get("content"))
            .and_then(super::textual_content)
        {
            text.push_str(&content);
        }
    }
    text
}
