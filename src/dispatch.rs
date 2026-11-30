//! Front-door request dispatch: path canonicalisation and API authentication.

mod auth;
mod handler;

pub(crate) use auth::*;
pub(crate) use handler::*;
