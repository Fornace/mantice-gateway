//! Google's OpenAI-compatible chat endpoint intermittently ends a complete
//! stream with `[DONE]` but no `finish_reason` on any chunk. Observed
//! 2026-11-16 on gemini-4-carbon: the identical long tool-using request sent
//! directly to `/v1beta/openai/chat/completions` returned `finish_reason:
//! "stop"` once and omitted it twice, always followed by `[DONE]`. Strict chat
//! clients (Pi) reject such a turn and drop its tool calls. When the upstream
//! signalled clean completion with `[DONE]` after emitting text or tool calls,
//! supply the missing terminal chunk before `[DONE]`. Empty streams and EOF
//! without `[DONE]` keep their existing failure paths.
use crate::*;

/// Upstream URL prefix built by `prepare::prepare_gemini_openai_chat`.
const GEMINI_OPENAI_PATH: &str = "/v1beta/openai/";

pub(super) struct Completion {
    finished: bool,
    saw_text: bool,
    saw_tool_call: bool,
    id: Json,
    model: Json,
    created: Json,
}

impl Completion {
    pub(super) fn for_prepared(prepared: &PreparedRequest) -> Option<Self> {
        (prepared.provider_shape == "openai"
            && prepared.url.contains("generativelanguage.googleapis.com")
            && prepared.url.contains(GEMINI_OPENAI_PATH))
        .then_some(Self {
            finished: false,
            saw_text: false,
            saw_tool_call: false,
            id: Json::Null,
            model: Json::Null,
            created: Json::Null,
        })
    }

    /// Input is complete LF-delimited frames from the stream adapter.
    pub(super) fn complete(&mut self, bytes: Vec<u8>) -> Vec<u8> {
        if self.finished {
            return bytes;
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut output = String::with_capacity(text.len());
        for block in text.split_inclusive("\n\n") {
            match crate::sse::payload(block).as_deref() {
                Some("[DONE]") if !self.finished && (self.saw_text || self.saw_tool_call) => {
                    output.push_str(&self.terminal_frame());
                    self.finished = true;
                }
                Some("[DONE]") => {}
                Some(payload) => {
                    if let Ok(event) = Json::parse(payload.as_bytes()) {
                        self.observe(&event);
                    }
                }
                None => {}
            }
            output.push_str(block);
        }
        output.into_bytes()
    }

    fn observe(&mut self, event: &Json) {
        for (field, slot) in [
            ("id", &mut self.id),
            ("model", &mut self.model),
            ("created", &mut self.created),
        ] {
            if let Some(value) = event.get(field) {
                *slot = value.clone();
            }
        }
        let Some(choices) = event.get("choices").and_then(Json::as_array) else {
            return;
        };
        for choice in choices {
            if choice
                .get("finish_reason")
                .is_some_and(|reason| reason != &Json::Null)
            {
                self.finished = true;
            }
            let Some(delta) = choice.get("delta") else {
                continue;
            };
            self.saw_tool_call |= delta
                .get("tool_calls")
                .and_then(Json::as_array)
                .is_some_and(|calls| !calls.is_empty());
            self.saw_text |= delta
                .get("content")
                .and_then(Json::as_str)
                .is_some_and(|content| !content.is_empty());
        }
    }

    fn terminal_frame(&self) -> String {
        let finish = if self.saw_tool_call {
            "tool_calls"
        } else {
            "stop"
        };
        eprintln!(
            "gemini_openai_missing_finish_reason synthesized={finish} id={}",
            self.id.encode()
        );
        let chunk = object([
            ("id", self.id.clone()),
            ("object", Json::string("chat.completion.chunk")),
            ("created", self.created.clone()),
            ("model", self.model.clone()),
            (
                "choices",
                Json::Array(vec![object([
                    ("index", Json::number(0)),
                    ("delta", Json::Object(Json::object())),
                    ("finish_reason", Json::string(finish)),
                ])]),
            ),
        ]);
        format!("data: {}\n\n", chunk.encode())
    }
}
