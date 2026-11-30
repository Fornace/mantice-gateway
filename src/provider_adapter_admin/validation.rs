use crate::*;

use super::probe;

fn chat_result(result: &probe::Result) -> bool {
    matches!(result.kind.as_str(), "chat" | "vision")
}

pub(super) fn accepts(
    adapter: &provider_adapters::CompiledAdapter,
    baseline: &[probe::Result],
    validation: &[probe::Result],
) -> Result<(), String> {
    if baseline.len() != validation.len() {
        return Err("baseline and validation probe sets differ".to_string());
    }
    for (baseline, validation) in baseline.iter().zip(validation) {
        if !chat_result(validation) {
            if !validation.passed {
                return Err(format!("{} probe failed", validation.kind));
            }
            continue;
        }
        if !adapter.supports_buffered() {
            if baseline.buffered_passed || validation.buffered_passed {
                return Err("buffered:false lacks two failed live probes".to_string());
            }
        } else if !validation.buffered_passed {
            return Err("declared buffered capability failed".to_string());
        }
        if !adapter.supports_streaming() {
            if baseline.stream_passed || validation.stream_passed {
                return Err("streaming:false lacks two failed live probes".to_string());
            }
        } else if !validation.stream_passed {
            return Err("declared streaming capability failed".to_string());
        }
        if !adapter.supports_tools() {
            if baseline.tool_passed || validation.tool_passed {
                return Err("tools:false lacks two failed live probes".to_string());
            }
        } else if !validation.tool_passed {
            return Err("declared tools capability failed".to_string());
        }
        if !adapter.supports_buffered() && !adapter.supports_streaming() {
            return Err("chat adapter must support buffered or streaming requests".to_string());
        }
    }
    Ok(())
}
