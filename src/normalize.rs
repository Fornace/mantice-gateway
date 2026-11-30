//! Translate upstream responses back into the shape the client asked for.

mod empty;
mod fal_media;
mod gemini;
pub use gemini::{
    finish_reason as gemini_finish_reason, tool_calls as gemini_tool_calls,
    usage_metadata as gemini_usage,
};
mod ideogram;
mod image_size;
mod response;
mod synthetic;
mod text;

pub(crate) use empty::*;
pub(crate) use fal_media::*;
pub(crate) use ideogram::*;
pub(crate) use response::*;
pub(crate) use synthetic::*;
pub use text::*;
