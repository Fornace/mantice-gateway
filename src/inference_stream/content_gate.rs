//! Hold protocol scaffolding until semantic output makes replay unsafe.
use crate::*;

pub(super) struct Gate {
    pending: Vec<u8>,
    open: bool,
    measured: bool,
    protected: bool,
    generated: bool,
    responses: bool,
    failure: Option<String>,
}
impl Gate {
    pub(super) fn new(body: &[u8]) -> Self {
        Self {
            pending: Vec::new(),
            open: crate::response_content::has_server_tools(body),
            measured: false,
            protected: crate::response_content::has_server_tools(body),
            generated: false,
            responses: false,
            failure: None,
        }
    }
    /// Native Anthropic relays skip policy filtering: frames are the client's
    /// own protocol and the hosted-tool scaffolding below speaks Responses
    /// shapes an Anthropic stream never has.
    pub(super) fn passthrough() -> Self {
        Self {
            open: true,
            ..Self::new(b"{}")
        }
    }
    pub(super) fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        if self.failure.is_some() {
            return Vec::new();
        }
        let mut output = Vec::new();
        for block in String::from_utf8_lossy(bytes).split_inclusive("\n\n") {
            self.pending.extend_from_slice(block.as_bytes());
            let payload = crate::sse::payload(block);
            let event = payload
                .as_ref()
                .and_then(|s| Json::parse(s.as_bytes()).ok());
            if self.protected
                && !self.generated
                && !self.measured
                && payload.as_deref() == Some("[DONE]")
            {
                let message = "upstream hosted-tool response ended without output";
                self.failure = Some(message.into());
                self.pending.clear();
                output.extend_from_slice(&empty_failure(self.responses, message));
                break;
            }
            if let Some(event) = event {
                self.responses |= event
                    .get("type")
                    .and_then(Json::as_str)
                    .is_some_and(|kind| kind.starts_with("response."));
                self.generated |= crate::response_content::has_generated_output(&event);
                self.measured |= crate::response_content::length_is_measured(&event);
                if self.protected && !self.generated && !self.measured && empty_terminal(&event) {
                    // Chat usage can follow its finish_reason in a separate frame.
                    if !self.responses {
                        continue;
                    }
                    let message = "upstream hosted-tool response ended without output";
                    self.failure = Some(message.into());
                    self.pending.clear();
                    output.extend_from_slice(&empty_failure(self.responses, message));
                    break;
                }
                // Preserve the upstream's explicit incomplete reason even when
                // no output was generated. Dropping this terminal fabricates a
                // truncated-stream failure and retries an unchanged request.
                // Empty completed responses retain the existing failure path.
                if event.get("type").and_then(Json::as_str) == Some("response.incomplete") {
                    self.open = true;
                }
                if self.generated || self.measured {
                    self.open = true;
                }
                // Explicit failures must retain their protocol error envelope.
                if upstream_event_error::from_event(&event).is_some() {
                    self.open = true;
                }
            }
            // The upstream transport bounds total response bytes before this
            // gate. Responses metadata echoes tool schemas and can exceed 64KiB
            // in a single valid response.created frame; do not impose a second,
            // smaller limit before generated output arrives.
            if self.open {
                output.append(&mut self.pending);
            }
        }
        output
    }
    pub(super) fn finish(&mut self) -> Vec<u8> {
        if self.protected
            && !self.generated
            && !self.measured
            && !self.pending.is_empty()
            && self.failure.is_none()
        {
            let message = "upstream hosted-tool response ended without output";
            self.failure = Some(message.into());
            self.pending.clear();
            return empty_failure(self.responses, message);
        }
        Vec::new()
    }
    pub(super) fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }
}

fn empty_terminal(event: &Json) -> bool {
    matches!(
        event.get("type").and_then(Json::as_str),
        Some("response.completed" | "response.incomplete")
    ) || event
        .get("choices")
        .and_then(Json::as_array)
        .is_some_and(|choices| {
            choices.iter().any(|choice| {
                matches!(
                    choice.get("finish_reason").and_then(Json::as_str),
                    Some("stop" | "length" | "tool_calls")
                )
            })
        })
}

fn empty_failure(responses: bool, message: &str) -> Vec<u8> {
    if responses {
        error_contract::responses_failed_event_body(
            "server_error",
            "upstream_empty_response",
            message,
            None,
        )
    } else {
        responses_chat_stream::ResponsesChatStream::error_terminal_stream_with_code(
            "mantice",
            "error",
            "upstream_empty_response",
            message,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn role_and_empty_length_do_not_commit() {
        let mut gate = Gate::new(b"{}");
        assert!(
            gate.push(b"data: {\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n")
                .is_empty()
        );
        assert!(gate.push(b"data: {\"choices\":[{\"finish_reason\":\"length\"}],\"usage\":{\"completion_tokens\":0}}\n\ndata: [DONE]\n\n").is_empty());
    }
    #[test]
    fn delayed_usage_and_real_output_release_metadata() {
        let mut gate = Gate::new(b"{}");
        assert!(
            gate.push(b"data: {\"type\":\"response.created\"}\n\n")
                .is_empty()
        );
        let output = gate.push(b"data: {\"type\":\"response.incomplete\",\"response\":{\"usage\":{\"output_tokens\":20}}}\n\n");
        assert!(String::from_utf8_lossy(&output).contains("response.created"));
        let mut gate = Gate::new(b"{}");
        assert!(
            !gate
                .push(b"data: {\"choices\":[{\"delta\":{\"content\":\"hello\"}}]}\n\n")
                .is_empty()
        );
        assert!(!gate.push(b"data: [DONE]\n\n").is_empty());
    }
}

#[cfg(test)]
mod anthropic_tests {
    use super::*;

    /// Native anthropic relays skip policy filtering entirely: every complete
    /// frame reaches the client regardless of Responses-shaped evidence.
    #[test]
    fn passthrough_gate_forwards_every_frame() {
        let mut gate = Gate::passthrough();
        let first = gate
            .push(b"event: message_start\ndata: {\"type\":\"message_start\",\"message\":{}}\n\n");
        assert!(String::from_utf8_lossy(&first).contains("message_start"));
        let second = gate.push(
            b"event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"hi\"}}\n\n",
        );
        assert!(String::from_utf8_lossy(&second).contains("text_delta"));
        assert!(gate.finish().is_empty());
        assert!(gate.failure().is_none());
    }
}
