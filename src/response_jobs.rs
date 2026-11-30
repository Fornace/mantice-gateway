use crate::*;

mod acceptance;
mod accounting;
mod admission;
mod auth;
mod charges;
mod context;
mod identity;
mod ledger;
mod locator;
mod maintenance;
mod observation;
mod poll_queue;
mod poll_transport;
mod quota;
mod reconcile;
mod reconnect;
mod resource;
mod resource_index;
mod settlement;
mod snapshot_follow;
mod submission;
mod submission_handle;
mod submission_state;
mod target;
mod transport;
mod wire_format;

pub(crate) use admission::PreparationError;
pub(crate) use auth::authenticate;
pub(crate) use context::Context;
pub(crate) use locator::{Binding, LocatorKey};
pub(crate) use reconcile::spawn;
pub(crate) use reconnect::request;
pub(crate) use resource::{handle as handle_resource, is_resource};
pub(crate) use submission::record_settlement;
pub(crate) use submission::{prepare as prepare_submission, settle as settle_submission};

/// Independent signing key and accounting journal, shared across generations.
/// No prompt, response content, or upstream credential is stored here.
pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    ledger::initialize(database)?;
    poll_queue::initialize(database)?;
    let connection = database.connect()?;
    connection.exec(
        "PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS response_job_signing_key(
           id INTEGER PRIMARY KEY CHECK(id=1), secret TEXT NOT NULL
         )",
    )?;
    let mut existing =
        connection.prepare("SELECT secret FROM response_job_signing_key WHERE id=1")?;
    if existing.step()? == SQLITE_ROW {
        validate_key(&existing.text(0))?;
        drop(existing);
        return resource_index::initialize(database, &LocatorKey::load(database)?);
    }
    drop(existing);
    let secret = secure_random::secret()?;
    let mut insert = connection
        .prepare("INSERT OR IGNORE INTO response_job_signing_key(id,secret) VALUES(1,?)")?;
    insert.bind_text(1, &secret)?;
    insert.done()?;
    drop(insert);
    resource_index::initialize(database, &LocatorKey::load(database)?)
}

fn validate_key(secret: &str) -> Result<(), String> {
    if secret.len() == 48 && secret.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err("invalid Responses job signing key; refusing to replace existing identity".to_string())
    }
}
