//! Completion evidence for buffered responses and the bytes delivered in SSE.
use crate::*;

pub(super) fn response_successful(response: &HttpResponse) -> bool {
    // Upstream completion already checked the original requested choice count.
    // Final normalization must preserve complete output, not invent n=1.
    let request = Json::parse(&response.body)
        .ok()
        .and_then(|body| {
            body.get("choices")
                .and_then(Json::as_array)
                .map(|choices| object([("n", Json::number(choices.len()))]).encode())
        })
        .unwrap_or_else(|| "{}".to_string());
    buffered_successful(
        response.status,
        &response.content_type,
        &response.body,
        request.as_bytes(),
    )
}

pub(crate) fn buffered_successful(
    status: u16,
    content_type: &str,
    bytes: &[u8],
    request: &[u8],
) -> bool {
    if !(200..300).contains(&status) {
        return false;
    }
    if content_type
        .to_ascii_lowercase()
        .contains("text/event-stream")
    {
        let mut stream = Stream::new(request);
        stream.push(bytes);
        return stream.successful();
    }
    let Ok(body) = Json::parse(bytes) else {
        return false;
    };
    if body.get("error").is_some_and(|error| error != &Json::Null) {
        return false;
    }
    if body.get("object").and_then(Json::as_str) == Some("response") {
        return body.get("status").and_then(Json::as_str) == Some("completed")
            && body
                .get("output")
                .and_then(Json::as_array)
                .is_some_and(|items| !items.is_empty());
    }
    if let Some(choices) = body.get("choices").and_then(Json::as_array) {
        let expected = Stream::new(request).expected;
        let indices: BTreeSet<u64> = choices
            .iter()
            .enumerate()
            .map(|(position, choice)| {
                choice
                    .get("index")
                    .and_then(Json::as_u64)
                    .unwrap_or(position as u64)
            })
            .collect();
        return choices.len() as u64 == expected
            && indices.len() as u64 == expected
            && indices.iter().all(|index| *index < expected)
            && choices.iter().all(|choice| {
                matches!(
                    choice.get("finish_reason").and_then(Json::as_str),
                    Some("stop" | "tool_calls" | "function_call")
                ) && (choice
                    .get("text")
                    .and_then(Json::as_str)
                    .is_some_and(|text| !text.trim().is_empty())
                    || choice.get("message").is_some_and(visible_message))
            });
    }
    body.get("type").and_then(Json::as_str) == Some("message")
        && matches!(
            body.get("stop_reason").and_then(Json::as_str),
            Some("end_turn" | "tool_use" | "stop_sequence")
        )
        && body
            .get("content")
            .and_then(Json::as_array)
            .is_some_and(|items| !items.is_empty())
}

fn visible_message(message: &Json) -> bool {
    message
        .get("content")
        .and_then(Json::as_str)
        .is_some_and(|text| !text.is_empty())
        || message
            .get("tool_calls")
            .and_then(Json::as_array)
            .is_some_and(|calls| !calls.is_empty())
}

/// Bounded, incremental evidence. It retains no transcript, only partial SSE
/// framing plus completion flags for the requested choices.
pub(crate) struct Stream {
    frames: crate::sse::Frames,
    expected: u64,
    choices: BTreeMap<u64, bool>,
    completed: bool,
    anthropic: bool,
    anthropic_stopped: bool,
    visible: bool,
    failed: bool,
}

impl Stream {
    pub(crate) fn new(request: &[u8]) -> Self {
        let expected = Json::parse(request)
            .ok()
            .and_then(|body| body.get("n").and_then(Json::as_u64))
            .unwrap_or(1)
            .max(1);
        Self {
            frames: crate::sse::Frames::new(),
            expected,
            choices: BTreeMap::new(),
            completed: false,
            anthropic: false,
            anthropic_stopped: false,
            visible: false,
            failed: false,
        }
    }

    pub(crate) fn push(&mut self, bytes: &[u8]) {
        // Oversized frames are not suitable continuity evidence. Delivery has
        // its own limits; refusing affinity never replaces a valid response.
        if self.failed || self.frames.pending_len().saturating_add(bytes.len()) > 4 * 1024 * 1024 {
            self.failed = true;
            return;
        }
        for frame in self.frames.push(bytes) {
            let Ok(block) = std::str::from_utf8(&frame) else {
                self.failed = true;
                continue;
            };
            if block
                .lines()
                .filter_map(|line| line.strip_prefix("event:"))
                .any(|name| {
                    matches!(
                        name.trim(),
                        "error" | "response.failed" | "response.incomplete"
                    )
                })
            {
                self.failed = true;
            }
            let Some(payload) = crate::sse::payload(block) else {
                continue;
            };
            if payload.trim() == "[DONE]" {
                self.completed = true;
                continue;
            }
            let Ok(event) = Json::parse(payload.as_bytes()) else {
                self.failed = true;
                continue;
            };
            self.observe(&event);
        }
    }

    fn observe(&mut self, event: &Json) {
        self.failed |= event.get("error").is_some_and(|value| value != &Json::Null);
        if let Some(response) = event.get("response") {
            self.failed |= response
                .get("error")
                .is_some_and(|value| value != &Json::Null)
                || response
                    .get("status")
                    .and_then(Json::as_str)
                    .is_some_and(|status| matches!(status, "failed" | "incomplete" | "cancelled"));
            if event.get("type").and_then(Json::as_str) == Some("response.completed") {
                self.failed |= response.get("status").and_then(Json::as_str) != Some("completed");
            }
            self.visible |= response
                .get("output")
                .and_then(Json::as_array)
                .is_some_and(|items| !items.is_empty());
        }
        self.visible |= event
            .get("delta")
            .and_then(Json::as_str)
            .is_some_and(|text| !text.is_empty());
        match event.get("type").and_then(Json::as_str) {
            Some("error" | "response.failed" | "response.incomplete" | "response.cancelled") => {
                self.failed = true
            }
            Some("response.completed") => self.completed = true,
            Some("message_stop") => {
                self.anthropic = true;
                self.completed = true;
            }
            Some("content_block_start") => {
                self.visible |= event.get("content_block").is_some_and(|block| {
                    block.get("type").and_then(Json::as_str) == Some("tool_use")
                        || block
                            .get("text")
                            .and_then(Json::as_str)
                            .is_some_and(|text| !text.is_empty())
                });
            }
            Some("content_block_delta") => {
                self.visible |= event.get("delta").is_some_and(|delta| {
                    ["text", "partial_json"].iter().any(|key| {
                        delta
                            .get(key)
                            .and_then(Json::as_str)
                            .is_some_and(|text| !text.is_empty())
                    })
                });
            }
            Some("message_delta") => {
                if let Some(reason) = event
                    .get("delta")
                    .and_then(|delta| delta.get("stop_reason"))
                    .and_then(Json::as_str)
                {
                    self.anthropic_stopped =
                        matches!(reason, "end_turn" | "tool_use" | "stop_sequence");
                    self.failed |= !self.anthropic_stopped;
                }
            }
            _ => {}
        }
        if let Some(choices) = event.get("choices").and_then(Json::as_array) {
            for choice in choices {
                let index = choice.get("index").and_then(Json::as_u64).unwrap_or(0);
                if index >= self.expected {
                    self.failed = true;
                    continue;
                }
                let done = self.choices.entry(index).or_default();
                for field in ["delta", "message"] {
                    self.visible |= choice.get(field).is_some_and(visible_message);
                }
                if let Some(reason) = choice.get("finish_reason").and_then(Json::as_str) {
                    if matches!(reason, "stop" | "tool_calls" | "function_call") {
                        *done = true;
                    } else {
                        self.failed = true;
                    }
                }
            }
        }
    }

    pub(crate) fn successful(&self) -> bool {
        let choices_done = self.choices.len() as u64 == self.expected
            && self.choices.values().all(|finished| *finished);
        !self.failed
            && (!self.anthropic || self.anthropic_stopped)
            && !self.frames.has_pending()
            && self.visible
            && if self.choices.is_empty() {
                self.completed
            } else {
                choices_done
            }
    }
}

#[cfg(test)]
fn successful(body: &[u8]) -> bool {
    let mut stream = Stream::new(b"{}");
    stream.push(body);
    stream.successful()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transport_eof_and_error_terminals_never_teach_a_preference() {
        for body in [
            "data: {\"choices\":[{\"delta\":{\"content\":\"partial\"}}]}\n\n",
            "data: [DONE]",
            "data: {\"error\":{\"message\":\"failed\"}}\n\ndata: [DONE]\n\n",
            "data: {\"type\":\"response.failed\"}\n\ndata: [DONE]\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"content_filter\"}]}\n\ndata: [DONE]\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"length\"}]}\n\ndata: [DONE]\n\n",
        ] {
            assert!(!successful(body.as_bytes()), "{body}");
        }
        assert!(!successful(b"data: [DONE]\n\n"));
        assert!(response_successful(&HttpResponse::json(200, Json::parse(
            br#"{"choices":[{"index":0,"message":{"content":"one"},"finish_reason":"stop"},{"index":1,"message":{"content":"two"},"finish_reason":"stop"}]}"#
        ).unwrap())));
        assert!(!buffered_successful(
            200,
            "application/json",
            br#"{"choices":[{"index":0,"message":{"content":"one"},"finish_reason":"stop"}]}"#,
            br#"{"n":2}"#
        ));
        assert!(!successful(b"data: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"partial\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n"));
        let visible = "data: {\"choices\":[{\"delta\":{\"content\":\"complete\"},\"finish_reason\":\"stop\"}]}\n\n";
        for terminal in [
            "data: [DONE]\r\n\r\n",
            "data: [DONE]\r\r",
            "data: {\"type\":\ndata: \"response.completed\"}\n\n",
        ] {
            assert!(successful(format!("{visible}{terminal}").as_bytes()));
        }
        assert!(!successful(
            format!("{visible}event: error\ndata: {{\"message\":\"failed\"}}\n\ndata: [DONE]\n\n")
                .as_bytes()
        ));
    }
}
