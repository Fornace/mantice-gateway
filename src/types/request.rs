use crate::*;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ClientShape {
    OpenAiChat,
    OpenAiCompletion,
    OpenAiResponses,
    Anthropic,
    Embeddings,
    AudioSpeech,
    AudioTranscription,
    ImageEdit,
    ImageGeneration,
    VideoGeneration,
    MediaTask,
    /// TypeSafe System One (`POST /v1/systemone`): one state evaluated against
    /// named typed questions. JSON in, JSON out, buffered, no messages, no
    /// streaming, no tools. See `systemone.rs`.
    SystemOne,
}

#[derive(Clone)]
pub struct CanonicalMessage {
    pub role: String,
    pub content: String,
}

pub struct PreparedRequest {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub direct: bool,
    pub legacy_completion_chat_adapter: bool,
    pub provider_shape: String,
    pub adapter: Option<Arc<provider_adapters::CompiledAdapter>>,
}

/// Status zero is an internal non-writing connection-error probe, not HTTP.
pub type ClientStreamSink<'a> = &'a mut dyn FnMut(u16, &str, &[u8]) -> bool;
