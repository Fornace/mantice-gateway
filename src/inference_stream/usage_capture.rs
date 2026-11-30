//! Retains upstream usage frames from a streamed attempt so the ledger
//! records the provider's own token counts instead of an estimate.
//! Only complete SSE blocks carrying a usage object are kept; all other
//! stream bytes stay transient.
use super::*;

#[derive(Default)]
pub(crate) struct UsageCapture {
    frames: Vec<u8>,
}

impl UsageCapture {
    /// `chunk` is complete LF-delimited output at the parsed upstream
    /// boundary, before any content gating or suppression.
    pub(crate) fn push(&mut self, chunk: &[u8]) {
        let text = String::from_utf8_lossy(chunk);
        for block in text.split_terminator("\n\n") {
            let Some(payload) = crate::sse::payload(block) else {
                continue;
            };
            // Literal prefilter: a usage object is required for capture.
            if !payload.contains("\"usage\"") && !payload.contains("\"usageMetadata\"") {
                continue;
            }
            let Ok(value) = Json::parse(payload.as_bytes()) else {
                continue;
            };
            if crate::usage::usage_from_json(&value).is_none() {
                continue;
            }
            self.frames.extend_from_slice(b"data: ");
            self.frames
                .extend_from_slice(compact_usage_frame(&value).as_bytes());
            self.frames.extend_from_slice(b"\n\n");
        }
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.frames
    }
}

/// Retain only usage in a synthetic frame. Completion envelopes, chat deltas
/// and message_start may all contain generated content alongside usage.
fn compact_usage_frame(value: &Json) -> String {
    let mut usage = crate::usage::usage_object(value)
        .expect("validated usage object")
        .clone();
    // OpenAI subscription usage attributes tokens to every input item. It grows
    // with the conversation (hundreds of KB per frame) and nothing reads it.
    if let Json::Object(fields) = &mut usage {
        fields.remove("attribution");
    }
    let gemini = value.get("usageMetadata").is_some()
        || value
            .get("response")
            .is_some_and(|response| response.get("usageMetadata").is_some());
    object([(if gemini { "usageMetadata" } else { "usage" }, usage)]).encode()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retains_only_the_latest_usage_frame() {
        let mut capture = UsageCapture::default();
        capture.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n");
        capture.push(b"data: {\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\n");
        capture.push(b"data: [DONE]\n\n");
        capture.push(b"data: {\"usage\":{\"prompt_tokens\":20,\"prompt_tokens_details\":{\"cached_tokens\":18},\"completion_tokens\":5}}\n\n");
        let normalized = crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0);
        assert_eq!(normalized.input_tokens, 20);
        assert_eq!(normalized.cached_input_tokens, 18);
        assert_eq!(normalized.output_tokens, 5);
    }

    #[test]
    fn retains_split_usage_across_frames() {
        let mut capture = UsageCapture::default();
        capture.push(
            b"data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":50,\"cache_read_input_tokens\":40}}}\n\n",
        );
        capture.push(b"data: {\"type\":\"message_delta\",\"usage\":{\"output_tokens\":7}}\n\n");
        let normalized = crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0);
        assert_eq!(normalized.input_tokens, 90);
        assert_eq!(normalized.cached_input_tokens, 40);
        assert_eq!(normalized.output_tokens, 7);
    }

    #[test]
    fn anthropic_event_framing_split_usage_is_captured() {
        let mut capture = UsageCapture::default();
        capture.push(
            b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":120,\"cache_creation_input_tokens\":30,\"cache_read_input_tokens\":0}}}\n\n",
        );
        capture.push(b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"answer\"}}\n\n");
        capture.push(
            b"event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":9}}\n\n",
        );
        capture.push(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
        let normalized = crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0);
        assert_eq!(normalized.input_tokens, 150);
        assert_eq!(normalized.cached_input_tokens, 0);
        assert_eq!(normalized.output_tokens, 9);
    }

    #[test]
    fn ignores_frames_without_usage() {
        let mut capture = UsageCapture::default();
        capture.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\ndata: [DONE]\n\n");
        assert!(capture.bytes().is_empty());
    }

    #[test]
    fn responses_completion_keeps_only_the_usage_object() {
        let mut capture = UsageCapture::default();
        capture.push(
            b"data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_1\",\"output\":[{\"type\":\"message\",\"content\":[{\"type\":\"output_text\",\"text\":\"a very long generated answer\"}]}],\"usage\":{\"input_tokens\":31,\"input_tokens_details\":{\"cached_tokens\":9},\"output_tokens\":4}}}\n\n",
        );
        let retained = String::from_utf8_lossy(capture.bytes()).into_owned();
        assert!(!retained.contains("generated answer"));
        assert!(!retained.contains("output_text"));
        let normalized = crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0);
        assert_eq!(normalized.input_tokens, 31);
        assert_eq!(normalized.cached_input_tokens, 9);
        assert_eq!(normalized.output_tokens, 4);
    }

    #[test]
    fn responses_usagemetadata_is_compacted_too() {
        let mut capture = UsageCapture::default();
        capture.push(
            b"data: {\"type\":\"response.completed\",\"response\":{\"output\":[{\"text\":\"secret content\"}],\"usageMetadata\":{\"promptTokenCount\":12,\"candidatesTokenCount\":3,\"cachedContentTokenCount\":5}}}\n\n",
        );
        let retained = String::from_utf8_lossy(capture.bytes()).into_owned();
        assert!(!retained.contains("secret content"));
        let normalized = crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0);
        assert_eq!(normalized.input_tokens, 12);
        assert_eq!(normalized.cached_input_tokens, 5);
        assert_eq!(normalized.output_tokens, 3);
    }

    #[test]
    fn chat_content_with_usage_is_not_retained() {
        let mut capture = UsageCapture::default();
        capture.push(b"data: {\"choices\":[{\"delta\":{\"content\":\"private generated content\"}}],\"usage\":{\"prompt_tokens\":3,\"completion_tokens\":2}}\n\n");
        assert!(!String::from_utf8_lossy(capture.bytes()).contains("private generated content"));
        assert_eq!(
            crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0).output_tokens,
            2
        );
    }

    #[test]
    fn per_item_attribution_is_not_retained() {
        let mut capture = UsageCapture::default();
        capture.push(b"data: {\"type\":\"response.completed\",\"response\":{\"usage\":{\"input_tokens\":40,\"input_tokens_details\":{\"cached_tokens\":30},\"output_tokens\":6,\"attribution\":{\"items\":{\"fc_1\":{\"input_tokens\":30}}}}}}\n\n");
        let retained = String::from_utf8_lossy(capture.bytes()).into_owned();
        assert!(!retained.contains("attribution"));
        let normalized = crate::usage::normalized_usage(capture.bytes(), "text/event-stream", 0);
        assert_eq!(normalized.input_tokens, 40);
        assert_eq!(normalized.cached_input_tokens, 30);
        assert_eq!(normalized.output_tokens, 6);
    }
}
