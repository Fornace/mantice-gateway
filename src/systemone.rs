//! Native System One validation and transport, independent of chat messages.
use crate::*;

mod answers;
mod assets;
mod capabilities;
mod request;
mod transport;

pub(crate) use answers::response_is_complete;
#[cfg(test)]
use answers::validate_answers;
pub(crate) use capabilities::{catalog_fields, input_limit};
#[cfg(test)]
use request::validate_request;
pub(crate) use request::validate_request_body;
pub(crate) use transport::{client_headers, forward_headers, parse_request, wrap_multipart};

pub(crate) const PATH: &str = "/v1/systemone";
const NOUL: &str = "noul";
const CHOICE: &str = "choice";
const SCORE: &str = "score";
const BOX: &str = "box";

#[cfg(test)]
mod tests;
