//! Completion evidence from complete frames actually forwarded to the client.
use crate::*;
use std::collections::BTreeMap;

pub(super) const TRUNCATED: &str = "upstream stream ended without a terminal event";

/// Anthropic SSE error terminal: one `error` event followed by `message_stop`
/// so Anthropic-SDK clients see a visible failed turn (F6).
pub(crate) fn anthropic_error_terminal_stream(message: &str) -> Vec<u8> {
    let bounded: String = message.chars().take(240).collect();
    let error = object([
        ("type", Json::string("error")),
        (
            "error",
            object([
                ("type", Json::string("api_error")),
                ("message", Json::string(bounded)),
            ]),
        ),
    ]);
    format!(
        "event: error\ndata: {}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
        error.encode()
    )
    .into_bytes()
}

/// Only a complete event from the expected upstream protocol can stop a read.
pub(super) fn protocol_end(api: &str, bytes: &[u8]) -> bool {
    String::from_utf8_lossy(bytes)
        .split_inclusive("\n\n")
        .filter(|block| block.ends_with("\n\n"))
        .any(|block| protocol_end_frame(api, block))
}

pub(super) fn protocol_end_frame(api: &str, block: &str) -> bool {
    let Some(payload) = crate::sse::payload(block) else {
        return false;
    };
    match api {
        "openai-chat" => payload.trim() == "[DONE]",
        "openai-responses" | "anthropic" | "bedrock" => {
            let Ok(event) = Json::parse(payload.as_bytes()) else {
                return false;
            };
            match (api, event.get("type").and_then(Json::as_str)) {
                (
                    "openai-responses",
                    Some("response.completed" | "response.incomplete" | "response.failed"),
                ) => event.get("response").and_then(Json::as_object).is_some(),
                ("anthropic" | "bedrock", Some("message_stop")) => true,
                _ => false,
            }
        }
        _ => false,
    }
}

pub(super) struct Terminal {
    complete: bool,
    expected_choices: u64,
    choices: BTreeMap<u64, bool>,
    failure: Option<String>,
}

impl Terminal {
    pub(super) fn new(body: &[u8]) -> Self {
        let expected_choices = Json::parse(body)
            .ok()
            .and_then(|body| body.get("n").and_then(Json::as_u64))
            .unwrap_or(1)
            .max(1);
        Self {
            complete: false,
            expected_choices,
            choices: BTreeMap::new(),
            failure: None,
        }
    }

    pub(super) fn observe(&mut self, bytes: &[u8]) {
        // The adapter emits complete LF-delimited frames, never partial frames.
        let text = String::from_utf8_lossy(bytes);
        for block in text.split_terminator("\n\n") {
            let Some(payload) = crate::sse::payload(block) else {
                continue;
            };
            if payload == "[DONE]" {
                self.complete = true;
                continue;
            }
            let Ok(event) = Json::parse(payload.as_bytes()) else {
                continue;
            };
            let kind = event.get("type").and_then(Json::as_str);
            if matches!(
                kind,
                Some("response.completed" | "response.incomplete" | "response.failed")
            ) {
                self.complete = true;
            }
            // Native Anthropic streams end with message_stop; their errors are
            // type:error events handled by upstream_event_error below.
            if kind == Some("message_stop") {
                self.complete = true;
            }
            if let Some(error) = upstream_event_error::from_event(&event) {
                self.failure = Some(upstream_event_error::encode(error));
            }
            if let Some(choices) = event.get("choices").and_then(Json::as_array) {
                for choice in choices {
                    let index = choice.get("index").and_then(Json::as_u64).unwrap_or(0);
                    let reason = choice.get("finish_reason").and_then(Json::as_str);
                    if reason == Some("error") {
                        self.failure.get_or_insert_with(|| {
                            "upstream stream reported a terminal failure".to_string()
                        });
                    }
                    if index < self.expected_choices {
                        *self.choices.entry(index).or_default() |=
                            reason.is_some_and(|r| !r.is_empty());
                    }
                }
            }
        }
    }

    pub(super) fn finish(&mut self) {
        let choices_finished = self.choices.len() as u64 >= self.expected_choices
            && self.choices.values().all(|finished| *finished);
        if !self.complete && !choices_finished && self.failure.is_none() {
            self.failure = Some(TRUNCATED.to_string());
        }
    }

    pub(super) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }
}

#[cfg(test)]
mod anthropic_tests {
    use super::*;

    #[test]
    fn message_stop_completes_the_stream() {
        let mut terminal = Terminal::new(b"{}");
        terminal.observe(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":5}}}\n\n");
        assert!(terminal.failure().is_none());
        terminal.observe(b"event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n");
        terminal.finish();
        assert!(terminal.failure().is_none());
    }

    #[test]
    fn anthropic_error_event_is_a_failure() {
        let mut terminal = Terminal::new(b"{}");
        terminal.observe(
            b"event: error\ndata: {\"type\":\"error\",\"error\":{\"type\":\"overloaded_error\",\"message\":\"Overloaded\"}}\n\n",
        );
        terminal.finish();
        let failure = terminal
            .failure()
            .expect("error event must fail the stream");
        assert!(failure.contains("overloaded_error"));
    }

    #[test]
    fn stream_without_message_stop_reports_truncation() {
        let mut terminal = Terminal::new(b"{}");
        terminal.observe(b"event: message_start\ndata: {\"type\":\"message_start\"}\n\n");
        terminal.finish();
        assert_eq!(terminal.failure(), Some(TRUNCATED));
    }

    #[test]
    fn anthropic_error_terminal_frames() {
        let terminal_bytes = anthropic_error_terminal_stream("boom");
        let frames = String::from_utf8_lossy(&terminal_bytes);
        assert!(frames.starts_with("event: error\n"));
        assert!(frames.contains("\"type\":\"api_error\""));
        assert!(frames.contains("\"message\":\"boom\""));
        assert!(frames.ends_with("event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"));
    }
}
