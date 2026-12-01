use std::sync::Arc;

use crate::{Json, provider_adapters, reasoning_stream};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StreamFlavor {
    OpenAiChat,
    OpenAiResponses,
}

pub(super) struct ReasoningStreamAdapter {
    flavor: StreamFlavor,
    api: String,
    frames: crate::sse::Frames,
    reasoning_started: bool,
    terminal: bool,
    pub(super) policy_filtered: bool,
    adapter: provider_adapters::StreamAdapter,
}

impl ReasoningStreamAdapter {
    pub(super) fn new(
        api: impl Into<String>,
        adapter: Arc<provider_adapters::CompiledAdapter>,
    ) -> Self {
        let api = api.into();
        Self {
            flavor: if api == "openai-responses" {
                StreamFlavor::OpenAiResponses
            } else {
                StreamFlavor::OpenAiChat
            },
            api,
            frames: crate::sse::Frames::new(),
            reasoning_started: false,
            terminal: false,
            policy_filtered: false,
            adapter: provider_adapters::StreamAdapter::new(adapter),
        }
    }

    pub(super) fn transform(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut output = String::new();
        if self.terminal {
            return Vec::new();
        }
        for block in self.frames.push(bytes) {
            let block = String::from_utf8_lossy(&block);
            self.transform_block(&block, &mut output);
            if super::terminal::protocol_end_frame(&self.api, &block) {
                self.terminal = true;
                break;
            }
        }
        output.into_bytes()
    }

    pub(super) fn exceeded(&self) -> bool {
        self.frames.exceeded() && !self.terminal
    }

    pub(super) fn terminal(&self) -> bool {
        self.terminal
    }

    pub(super) fn finish(&mut self) -> Vec<u8> {
        // EOF is not an SSE delimiter. Never invent completion of a partial frame.
        self.frames.discard_pending();
        Vec::new()
    }

    fn transform_block(&mut self, block: &str, output: &mut String) {
        if block.is_empty() {
            return;
        }
        let Some(payload) = crate::sse::payload(block) else {
            output.push_str(block);
            output.push_str("\n\n");
            return;
        };
        let payload = payload.trim();
        if payload.is_empty() || payload == "[DONE]" {
            output.push_str(block);
            output.push_str("\n\n");
            return;
        }
        let Ok(mut value) = Json::parse(payload.as_bytes()) else {
            output.push_str(block);
            output.push_str("\n\n");
            return;
        };
        if let Some(failed) = crate::responses_incomplete::failed_event(&value) {
            self.policy_filtered = true;
            output.push_str("event: response.failed\ndata: ");
            output.push_str(&failed.encode());
            output.push_str("\n\n");
            return;
        }
        let adapted = self.adapter.apply(&mut value, &self.api);
        if adapted.suppress {
            return;
        }
        if adapted.changed {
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
            output.push_str(block);
            output.push_str("\n\n");
        }
        let delta = match self.flavor {
            StreamFlavor::OpenAiChat => reasoning_stream::chat_chunk_reasoning_delta(&value),
            StreamFlavor::OpenAiResponses => reasoning_stream::responses_reasoning_delta(&value),
        };
        let Some(delta) = delta else { return };
        if !self.reasoning_started {
            output.push_str("event: mantice.reasoning.start\ndata: {}\n\n");
            self.reasoning_started = true;
        }
        output.push_str("event: mantice.reasoning.delta\ndata: ");
        output.push_str(&crate::object([("delta", Json::string(delta))]).encode());
        output.push_str("\n\n");
    }
}
