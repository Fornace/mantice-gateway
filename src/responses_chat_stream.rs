use std::collections::BTreeMap;

use crate::*;

mod emit;
mod failure;
mod usage;

/// Incremental OpenAI Responses SSE -> chat.completion.chunk SSE translator for the
/// OpenAI Responses API. Upstream events are buffered by frame and re-emitted as
/// chat chunks: text deltas become `delta.content`, reasoning summaries become
/// `delta.reasoning_content` (the OpenAI-compatible convention Z.AI/DeepSeek use),
/// function calls become indexed `delta.tool_calls` deltas.
///
/// Nothing is emitted for streams with no usable content, and terminal failures
/// before content emit nothing either: the caller treats an uncommitted stream as
/// a failed or empty attempt and can still fail over. `response.failed`/`error`
/// after content (and truncation at EOF) ends the stream with an OpenRouter-style
/// `error` frame plus `finish_reason: "error"` so stock clients surface a failed,
/// retryable turn instead of a silent empty success.
pub struct ResponsesChatStream {
    buffer: String,
    id: String,
    model: String,
    role_sent: bool,
    saw_content: bool,
    text: String,
    reasoning: String,
    refusal: String,
    saw_tool_calls: bool,
    saw_done: bool,
    failed: Option<String>,
    finished: bool,
    tool_calls: BTreeMap<u64, ToolCallState>,
}

struct ToolCallState {
    index: usize,
    arguments_sent: usize,
}

#[derive(Clone, Copy)]
enum StreamPart {
    Text,
    Reasoning,
    Refusal,
}

impl ResponsesChatStream {
    pub(super) fn new(model: &str) -> Self {
        Self {
            buffer: String::new(),
            id: "chatcmpl-mantice-stream".to_string(),
            model: model.to_string(),
            role_sent: false,
            saw_content: false,
            text: String::new(),
            reasoning: String::new(),
            refusal: String::new(),
            saw_tool_calls: false,
            saw_done: false,
            failed: None,
            finished: false,
            tool_calls: BTreeMap::new(),
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.buffer
            .push_str(&String::from_utf8_lossy(bytes).replace("\r\n", "\n"));
        let mut output = String::new();
        while let Some(index) = self.buffer.find("\n\n") {
            let block = self.buffer[..index].to_string();
            self.buffer.drain(..index + 2);
            self.process_block(&block, &mut output);
        }
        output.into_bytes()
    }

    /// Terminal bytes for a truncated stream that already emitted content. A clean
    /// `[DONE]` (or a terminal event) ends as a normal finish; EOF without any
    /// logical terminal is a truncation and ends with `finish_reason: "error"`.
    /// Streams without content stay empty so the caller can fail over instead of
    /// committing.
    pub(super) fn finish(&mut self) -> Vec<u8> {
        if self.finished {
            return Vec::new();
        }
        if !self.saw_done && self.failed.is_none() {
            self.failed = Some("upstream stream ended without a terminal event".to_string());
        }
        self.finished = true;
        if !self.saw_content {
            return Vec::new();
        }
        let reason = if self.failed.is_some() || !self.saw_done {
            "error"
        } else if self.saw_tool_calls {
            "tool_calls"
        } else {
            "stop"
        };
        let mut output = String::new();
        if reason == "error" {
            self.emit_failure(&mut output);
        }
        self.emit_finish(&mut output, reason);
        output.push_str("data: [DONE]\n\n");
        output.into_bytes()
    }

    /// The upstream terminal failure reason, when the stream ended in
    /// `response.failed`/`error`.
    pub(super) fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    /// Terminal bytes for a client stream that must end in a visible failure: an
    /// OpenRouter-style `error` frame, then a terminal chunk with an error
    /// `finish_reason`, then `[DONE]`. Strict chat consumers that ignore the
    /// frame still see the error terminal; OpenAI-SDK clients throw on the
    /// frame, which surfaces the failure as a retryable request error.
    pub(super) fn error_terminal_stream(
        model: &str,
        finish_reason: &str,
        message: &str,
    ) -> Vec<u8> {
        Self::error_terminal_stream_with_code(model, finish_reason, finish_reason, message)
    }

    pub fn error_terminal_stream_with_code(
        model: &str,
        finish_reason: &str,
        code: &str,
        message: &str,
    ) -> Vec<u8> {
        let terminal = object([
            ("id", Json::string("chatcmpl-mantice-stream")),
            ("object", Json::string("chat.completion.chunk")),
            ("model", Json::string(model)),
            (
                "choices",
                Json::Array(vec![object([
                    ("index", Json::number(0)),
                    ("delta", object([] as [(&str, Json); 0])),
                    ("finish_reason", Json::string(finish_reason)),
                ])]),
            ),
        ]);
        format!(
            "{}data: {}\n\ndata: [DONE]\n\n",
            error_frame(code, message),
            terminal.encode()
        )
        .into_bytes()
    }

    fn process_block(&mut self, block: &str, output: &mut String) {
        let payload = block
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(str::trim)
            .filter(|data| !data.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if payload.is_empty() {
            return;
        }
        if payload == "[DONE]" {
            self.saw_done = true;
            return;
        }
        let Ok(event) = Json::parse(payload.as_bytes()) else {
            return;
        };
        match event.get("type").and_then(Json::as_str) {
            Some("response.created") => {
                if let Some(id) = event
                    .get("response")
                    .and_then(|response| response.get("id"))
                    .and_then(Json::as_str)
                {
                    self.id = id.to_string();
                }
            }
            Some("response.output_text.delta") => {
                if let Some(delta) = event
                    .get("delta")
                    .and_then(Json::as_str)
                    .filter(|d| !d.is_empty())
                {
                    self.saw_content = true;
                    self.text.push_str(delta);
                    self.emit_delta(output, object([("content", Json::string(delta))]));
                }
            }
            Some("response.reasoning_summary_text.delta" | "response.reasoning_text.delta") => {
                if let Some(delta) = event
                    .get("delta")
                    .and_then(Json::as_str)
                    .filter(|d| !d.is_empty())
                {
                    self.saw_content = true;
                    self.reasoning.push_str(delta);
                    self.emit_delta(output, object([("reasoning_content", Json::string(delta))]));
                }
            }
            Some("response.output_text.done") => {
                self.emit_final_delta(&event, "text", StreamPart::Text, output);
            }
            Some("response.reasoning_summary_text.done" | "response.reasoning_text.done") => {
                self.emit_final_delta(&event, "text", StreamPart::Reasoning, output);
            }
            Some("response.refusal.delta") => {
                if let Some(delta) = event
                    .get("delta")
                    .and_then(Json::as_str)
                    .filter(|delta| !delta.is_empty())
                {
                    self.saw_content = true;
                    self.refusal.push_str(delta);
                    self.emit_delta(output, object([("refusal", Json::string(delta))]));
                }
            }
            Some("response.refusal.done") => {
                self.emit_final_delta(&event, "refusal", StreamPart::Refusal, output);
            }
            Some("response.output_item.added") => self.start_tool_call(&event, output),
            Some("response.function_call_arguments.delta") => {
                if let Some(delta) = event
                    .get("delta")
                    .and_then(Json::as_str)
                    .filter(|d| !d.is_empty())
                {
                    self.emit_arguments_delta(&event, delta, output);
                }
            }
            Some("response.function_call_arguments.done") => {
                if let Some(arguments) = event.get("arguments").and_then(Json::as_str) {
                    self.finish_tool_call(&event, arguments, output);
                }
            }
            Some("response.completed") => {
                // A completion with no assistant output is the silent-empty-turn
                // failure mode: emit nothing so the attempt stays uncommitted and
                // can fail over (or end in a visible error at exhaustion).
                if !self.saw_content {
                    return;
                }
                let usage = event
                    .get("response")
                    .and_then(|response| response.get("usage"))
                    .cloned();
                self.emit_finish(
                    output,
                    if self.saw_tool_calls {
                        "tool_calls"
                    } else {
                        "stop"
                    },
                );
                if let Some(usage) = usage {
                    self.emit_usage(output, &usage);
                }
                output.push_str("data: [DONE]\n\n");
                self.finished = true;
            }
            Some("response.incomplete") => {
                let reason = event
                    .get("response")
                    .and_then(|response| response.get("incomplete_details"))
                    .and_then(|details| details.get("reason"))
                    .and_then(Json::as_str);
                let finish = match reason {
                    Some("max_output_tokens") => "length",
                    Some("content_filter") => "content_filter",
                    _ => "error",
                };
                // Hidden reasoning can exhaust the output budget without deltas.
                // Preserve measured exhaustion; only an empty, unmeasured length
                // terminal stays uncommitted for recovery.
                if finish == "length"
                    && !self.saw_content
                    && !response_content::length_is_measured(&event)
                {
                    self.finished = true;
                    return;
                }
                if finish == "error" {
                    let message = format!(
                        "upstream response incomplete: {}",
                        reason.unwrap_or("unknown reason")
                    );
                    self.failed = Some(upstream_event_error::encode(object([
                        ("code", Json::string("upstream_response_incomplete")),
                        ("message", Json::string(&message)),
                    ])));
                    output.push_str(&error_frame("upstream_response_incomplete", &message));
                }
                self.emit_finish(output, finish);
                if let Some(usage) = event.get("response").and_then(|r| r.get("usage")) {
                    self.emit_usage(output, usage);
                }
                output.push_str("data: [DONE]\n\n");
                self.finished = true;
            }
            Some("response.failed" | "error") => self.fail(&event, output),
            _ => {}
        }
    }

    fn emit_final_delta(
        &mut self,
        event: &Json,
        source: &str,
        part: StreamPart,
        output: &mut String,
    ) {
        let Some(value) = event
            .get(source)
            .and_then(Json::as_str)
            .filter(|value| !value.is_empty())
        else {
            return;
        };
        let (emitted, target) = match part {
            StreamPart::Text => (&mut self.text, "content"),
            StreamPart::Reasoning => (&mut self.reasoning, "reasoning_content"),
            StreamPart::Refusal => (&mut self.refusal, "refusal"),
        };
        let Some(suffix) = value
            .strip_prefix(emitted.as_str())
            .filter(|suffix| !suffix.is_empty())
        else {
            return;
        };
        emitted.push_str(suffix);
        self.saw_content = true;
        self.emit_delta(output, object([(target, Json::string(suffix))]));
    }
}

/// An OpenRouter-style `error` frame. Strict chat consumers that ignore it still
/// see the error terminal chunk, while OpenAI-SDK clients throw `APIError` on it,
/// which turns a post-content failure into a retryable request error carrying the
/// upstream reason instead of a bare non-retryable `finish_reason: "error"`.
fn error_frame(code: &str, message: &str) -> String {
    let frame = object([(
        "error",
        object([
            ("message", Json::string(message)),
            ("code", Json::string(code)),
        ]),
    )]);
    format!("data: {}\n\n", frame.encode())
}

#[cfg(test)]
mod tests;
