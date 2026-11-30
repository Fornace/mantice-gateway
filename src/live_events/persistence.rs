use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use crate::{Database, SQLITE_ROW};

use super::{RETENTION_ROWS, RETENTION_SECONDS, RING_BYTES, StoredEvent};

const BATCH_SIZE: usize = 128;
const BATCH_WAIT: Duration = Duration::from_millis(50);
const REPLAY_ROWS: u64 = 10_000;

pub(super) fn initialize(database: &Database) -> Result<Vec<StoredEvent>, String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS live_routing_events(\
         id INTEGER PRIMARY KEY,at_ms INTEGER NOT NULL,event_type TEXT NOT NULL,payload TEXT NOT NULL);\
         CREATE INDEX IF NOT EXISTS live_routing_events_at_idx ON live_routing_events(at_ms);",
    )?;
    prune(database)?;
    load_replay(database, REPLAY_ROWS)
}

fn load_replay(database: &Database, limit: u64) -> Result<Vec<StoredEvent>, String> {
    let connection = database.connect()?;
    let cutoff = cutoff_millis();
    let mut statement = connection.prepare(
        "SELECT id,at_ms,event_type,payload FROM live_routing_events \
         WHERE at_ms>=? ORDER BY id DESC LIMIT ?",
    )?;
    statement.bind_i64(1, cutoff as i64)?;
    statement.bind_i64(2, limit as i64)?;
    let mut events = Vec::new();
    let mut replay_bytes = 0_usize;
    while statement.step()? == SQLITE_ROW {
        let event = StoredEvent {
            id: statement.integer(0).max(0) as u64,
            at_ms: statement.integer(1).max(0) as u64,
            kind: statement.text(2),
            payload: statement.text(3).into_bytes(),
        };
        let event_bytes = event.bytes();
        if event_bytes > RING_BYTES {
            continue;
        }
        if replay_bytes.saturating_add(event_bytes) > RING_BYTES {
            break;
        }
        replay_bytes += event_bytes;
        events.push(event);
    }
    events.reverse();
    Ok(events)
}

pub(super) fn spawn(database: Database, receiver: mpsc::Receiver<StoredEvent>) {
    thread::spawn(move || {
        while let Ok(first) = receiver.recv() {
            let mut batch = Vec::with_capacity(BATCH_SIZE);
            batch.push(first);
            while batch.len() < BATCH_SIZE {
                match receiver.recv_timeout(BATCH_WAIT) {
                    Ok(event) => batch.push(event),
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            super::journal::write_failures(&mut std::io::stderr().lock(), &batch);
            if let Err(error) = persist_batch(&database, &batch) {
                eprintln!("persist live routing event batch failed: {error}");
            }
        }
    });
}

fn persist_batch(database: &Database, events: &[StoredEvent]) -> Result<(), String> {
    let connection = database.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        for event in events {
            let mut statement = connection.prepare(
                "INSERT OR IGNORE INTO live_routing_events(id,at_ms,event_type,payload) \
                 VALUES(?,?,?,?)",
            )?;
            statement.bind_i64(1, event.id as i64)?;
            statement.bind_i64(2, event.at_ms as i64)?;
            statement.bind_text(3, &event.kind)?;
            statement.bind_text(4, std::str::from_utf8(&event.payload).unwrap_or("{}"))?;
            statement.done()?;
        }
        prune_connection(&connection)
    })();
    match result {
        Ok(()) => connection.exec("COMMIT"),
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}

fn prune(database: &Database) -> Result<(), String> {
    let connection = database.connect()?;
    prune_connection(&connection)
}

fn prune_connection(connection: &crate::DbConnection) -> Result<(), String> {
    let mut by_age = connection.prepare("DELETE FROM live_routing_events WHERE at_ms<?")?;
    by_age.bind_i64(1, cutoff_millis() as i64)?;
    by_age.done()?;
    let mut by_count = connection.prepare(
        "DELETE FROM live_routing_events WHERE id<=(\
         SELECT id FROM live_routing_events ORDER BY id DESC LIMIT 1 OFFSET ?)",
    )?;
    by_count.bind_i64(1, RETENTION_ROWS as i64)?;
    by_count.done()
}

fn cutoff_millis() -> u64 {
    super::now_millis().saturating_sub(RETENTION_SECONDS.saturating_mul(1_000))
}
