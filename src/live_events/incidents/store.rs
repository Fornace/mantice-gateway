use super::*;

const MAX_ROWS: i64 = 10_000;
pub(super) const MAX_ATTEMPTS: i64 = 3;

pub(super) fn connect(database: &Database) -> Result<DbConnection, String> {
    let connection = database.connect()?;
    // EXTRA also covers rollback-journal installations; FULL suffices in WAL.
    connection.exec("PRAGMA busy_timeout=100; PRAGMA synchronous=EXTRA;")?;
    Ok(connection)
}

pub(super) fn initialize(database: &Database) -> Result<(), String> {
    connect(database)?.exec(
        "CREATE TABLE IF NOT EXISTS session_diagnostic_incidents(
        scope TEXT PRIMARY KEY CHECK(length(scope)=64),
        request_id TEXT NOT NULL, started_event_id INTEGER NOT NULL,
        model TEXT NOT NULL, phase TEXT NOT NULL, reason TEXT NOT NULL,
        status INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL,
        policy_blocked INTEGER NOT NULL DEFAULT 0,
        lease_hash TEXT NOT NULL DEFAULT '', lease_until_ms INTEGER NOT NULL DEFAULT 0,
        attempts INTEGER NOT NULL DEFAULT 0, not_before_ms INTEGER NOT NULL DEFAULT 0,
        last_action TEXT NOT NULL DEFAULT 'observed',
        owner_hash TEXT NOT NULL DEFAULT '');
        CREATE INDEX IF NOT EXISTS session_diagnostic_incidents_phase
        ON session_diagnostic_incidents(phase,updated_at_ms,scope);",
    )
}

pub(super) fn transaction<T>(
    database: &Database,
    action: impl FnOnce(&DbConnection) -> Result<T, String>,
) -> Result<T, String> {
    let connection = connect(database)?;
    connection.exec("BEGIN IMMEDIATE;")?;
    let result = action(&connection).and_then(|value| {
        connection.exec("COMMIT;")?;
        Ok(value)
    });
    if result.is_err() {
        let _ = connection.exec("ROLLBACK;");
    }
    result
}

pub(super) fn capacity(connection: &DbConnection, scope: &str) -> Result<(), String> {
    let mut existing =
        connection.prepare("SELECT 1 FROM session_diagnostic_incidents WHERE scope=?")?;
    existing.bind_text(1, scope)?;
    if existing.step()? == SQLITE_ROW {
        return Ok(());
    }
    drop(existing);
    // Never delete unresolved/active incidents to accommodate a new session.
    connection.exec(&format!(
        "DELETE FROM session_diagnostic_incidents WHERE scope IN (
        SELECT scope FROM session_diagnostic_incidents
        WHERE phase IN ('gateway_success','client_disconnected')
        ORDER BY updated_at_ms DESC,scope DESC LIMIT -1 OFFSET {});",
        MAX_ROWS / 2
    ))?;
    let mut count = connection.prepare("SELECT count(*) FROM session_diagnostic_incidents")?;
    count.step()?;
    if count.integer(0) >= MAX_ROWS {
        return Err("incident capacity exhausted".into());
    }
    Ok(())
}

pub(super) fn list(database: &Database, cursor: &str) -> Result<Json, String> {
    let connection = connect(database)?;
    let mut query = connection.prepare(
        "SELECT scope,request_id,model,phase,reason,status,
        updated_at_ms,policy_blocked,lease_until_ms,attempts,not_before_ms,last_action
        FROM session_diagnostic_incidents WHERE scope>? ORDER BY scope LIMIT 101",
    )?;
    query.bind_text(1, cursor)?;
    let mut rows = Vec::new();
    let mut last = String::new();
    let mut more = false;
    while query.step()? == SQLITE_ROW {
        if rows.len() == 100 {
            more = true;
            break;
        }
        last = query.text(0);
        rows.push(object([
            ("scope", Json::string(&last)),
            ("request_id", Json::string(query.text(1))),
            ("model", Json::string(query.text(2))),
            ("phase", Json::string(query.text(3))),
            ("reason", Json::string(query.text(4))),
            ("status", Json::number(query.integer(5))),
            ("updated_at_ms", Json::number(query.integer(6))),
            ("policy_blocked", Json::Bool(query.integer(7) != 0)),
            ("lease_until_ms", Json::number(query.integer(8))),
            ("attempts", Json::number(query.integer(9))),
            ("not_before_ms", Json::number(query.integer(10))),
            ("last_action", Json::string(query.text(11))),
        ]));
    }
    Ok(object([
        ("data", Json::Array(rows)),
        (
            "next_cursor",
            if more { Json::string(last) } else { Json::Null },
        ),
    ]))
}
