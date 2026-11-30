//! Media tasks: asynchronous video editing and dubbing routes.
//!
//! Submission and polling live under `/v1/media/tasks`; the request contract
//! is defined in `spec`, and the in-memory task registry in `registry`.
mod registry;
mod spec;

pub(crate) use registry::*;
pub(crate) use spec::*;
