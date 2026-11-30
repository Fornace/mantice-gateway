//! Principal-owned OpenAI batch resources and the durable gateway worker.
use crate::*;
mod api;
pub(crate) mod context;
mod files;
mod schema;
mod store;
mod worker;

pub(crate) use api::{handle, is_resource};
pub(crate) use files::configured_dir as configured_batch_files_dir;
pub(crate) use schema::initialize;
pub(crate) use worker::{blocking_calls, spawn};

type BatchResult<T> = Result<T, BatchError>;
struct BatchError {
    status: u16,
    message: String,
}
impl From<String> for BatchError {
    fn from(message: String) -> Self {
        Self {
            status: 500,
            message,
        }
    }
}
impl From<&str> for BatchError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}
impl From<std::io::Error> for BatchError {
    fn from(error: std::io::Error) -> Self {
        error.to_string().into()
    }
}
fn invalid(message: impl Into<String>) -> BatchError {
    BatchError {
        status: 400,
        message: message.into(),
    }
}
fn missing() -> BatchError {
    BatchError {
        status: 404,
        message: "batch resource not found".into(),
    }
}
fn owner(principal: &ApiPrincipal) -> BatchResult<String> {
    match principal {
        ApiPrincipal::ApiToken(hash) | ApiPrincipal::DeferredToken(hash, _) => Ok(hash.clone()),
        ApiPrincipal::Administrator => Ok("administrator".into()),
        _ => Err(BatchError {
            status: 401,
            message: "authenticated batch principal required".into(),
        }),
    }
}
fn resource_id(prefix: &str) -> BatchResult<String> {
    Ok(format!("{prefix}_{}", secure_random::secret()?))
}
fn required<'a>(value: &'a Json, key: &str) -> BatchResult<&'a str> {
    value
        .get(key)
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(format!("{key} must be a nonempty string")))
}
fn changed(connection: &DbConnection) -> BatchResult<()> {
    let mut row = connection.prepare("SELECT changes()")?;
    if row.step()? != SQLITE_ROW || row.integer(0) != 1 {
        return Err("batch mutation did not update exactly one row"
            .to_string()
            .into());
    }
    Ok(())
}
