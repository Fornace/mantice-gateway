//! Admin and control-plane HTTP surface behind /admin.

mod credentials;
mod discovery;
mod discovery_catalogue;
mod federated;
mod providers;
mod registry;
mod reset_quota;
mod router;
mod stats;

pub(crate) use credentials::*;
pub(crate) use discovery::*;
pub(crate) use discovery_catalogue::*;
pub(crate) use federated::*;
pub use providers::*;
pub(crate) use registry::*;
pub(crate) use reset_quota::*;
pub(crate) use router::*;
pub(crate) use stats::*;
