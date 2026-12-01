//! Byte transformer between upstream SSE and the client sink. Direct providers
//! relay verbatim (gaining reasoning side-events); the Responses adapter
//! translates Responses API events into chat.completion.chunk frames.

use super::*;

pub(super) enum Transform {
    Plugin(Box<dyn plugin::StreamTransform>),
    Relay {
        adapter: reasoning::ReasoningStreamAdapter,
        terminal: terminal::Terminal,
        gate: content_gate::Gate,
        gemini_finish: Option<super::gemini_finish::Completion>,
    },
    ResponsesChat {
        adapter: reasoning::ReasoningStreamAdapter,
        translator: responses_chat_stream::ResponsesChatStream,
    },
}

/// One push through the transform: the parsed upstream boundary before any
/// content gating or suppression, and the bytes destined for the client sink.
pub(super) struct Pushed {
    pub(super) boundary: Vec<u8>,
    pub(super) output: Vec<u8>,
}

impl Transform {
    pub(super) fn for_prepared(
        prepared: &PreparedRequest,
        model: &str,
        shape: ClientShape,
    ) -> Self {
        if let Some(transform) = plugin::active_plugin().stream_transform(prepared, shape, model) {
            return Self::Plugin(transform);
        }
        let adapter = prepared
            .adapter
            .clone()
            .unwrap_or_else(provider_adapters::standard);
        let api = provider_adapters::upstream_api(prepared, shape);
        if prepared.provider_shape == "openai-responses" && shape != ClientShape::OpenAiResponses {
            Transform::ResponsesChat {
                adapter: reasoning::ReasoningStreamAdapter::new(api, adapter),
                translator: responses_chat_stream::ResponsesChatStream::new(model),
            }
        } else {
            Transform::Relay {
                adapter: reasoning::ReasoningStreamAdapter::new(api, adapter),
                terminal: terminal::Terminal::new(&prepared.body),
                gate: if prepared.direct && prepared.provider_shape == "anthropic" {
                    content_gate::Gate::passthrough()
                } else {
                    content_gate::Gate::new(&prepared.body)
                },
                gemini_finish: super::gemini_finish::Completion::for_prepared(prepared),
            }
        }
    }

    pub(super) fn push(&mut self, bytes: &[u8]) -> Pushed {
        match self {
            Self::Plugin(stream) => {
                let chunk = stream.push(bytes);
                Pushed {
                    boundary: chunk.boundary,
                    output: chunk.output,
                }
            }
            Transform::Relay {
                adapter,
                terminal,
                gate,
                gemini_finish,
            } => {
                let mut boundary = adapter.transform(bytes);
                if let Some(completion) = gemini_finish {
                    boundary = completion.complete(boundary);
                }
                terminal.observe(&boundary);
                Pushed {
                    output: gate.push(&boundary),
                    boundary,
                }
            }
            Transform::ResponsesChat {
                adapter,
                translator,
            } => {
                let boundary = adapter.transform(bytes);
                Pushed {
                    output: translator.push(&boundary),
                    boundary,
                }
            }
        }
    }

    pub(super) fn finish(&mut self) -> Vec<u8> {
        match self {
            Self::Plugin(stream) => stream.finish(),
            Transform::Relay {
                adapter,
                terminal,
                gate,
                ..
            } => {
                let output = adapter.finish();
                terminal.observe(&output);
                terminal.finish();
                let mut output = gate.push(&output);
                output.extend_from_slice(&gate.finish());
                output
            }
            Transform::ResponsesChat {
                adapter,
                translator,
            } => {
                let mut output = translator.push(&adapter.finish());
                output.extend_from_slice(&translator.finish());
                output
            }
        }
    }

    /// Logical failure from native or translated stream completion.
    pub(super) fn failure_reason(&self) -> Option<&str> {
        match self {
            Self::Plugin(stream) => stream.failure_reason(),
            Transform::Relay { terminal, gate, .. } => {
                terminal.failure().or_else(|| gate.failure())
            }
            Transform::ResponsesChat { translator, .. } => translator.failure(),
        }
    }

    pub(super) fn terminal(&self) -> bool {
        match self {
            Self::Relay { adapter, .. } | Self::ResponsesChat { adapter, .. } => adapter.terminal(),
            Self::Plugin(_) => false,
        }
    }

    pub(super) fn exceeded(&self) -> bool {
        match self {
            Self::Relay { adapter, .. } | Self::ResponsesChat { adapter, .. } => adapter.exceeded(),
            Self::Plugin(_) => false,
        }
    }

    pub(super) fn policy_filtered(&self) -> bool {
        match self {
            Self::Plugin(stream) => stream.policy_filtered(),
            Self::Relay { adapter, .. } | Self::ResponsesChat { adapter, .. } => {
                adapter.policy_filtered
            }
        }
    }

    /// Translating transforms commit only once usable content exists, so an empty
    /// upstream stream can still fail over exactly like a buffered empty completion.
    pub(super) fn lazy_headers(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
