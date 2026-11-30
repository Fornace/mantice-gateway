//! Usage accounting: the recorded event shape and upstream usage normalisation.

mod event;
mod metadata;
pub(crate) use metadata::*;
mod input_observation;
mod normalize;

pub(crate) use event::*;
pub(crate) use input_observation::note_response_input;
pub(crate) use normalize::*;
