use super::*;

pub(super) const TTL: u64 = 1_200;
const MAX_ROWS: u64 = 4_096;

pub(super) struct Preference {
    pub(super) registry: String,
    pub(super) destination: String,
    pub(super) revision: String,
}

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS session_route_preferences(
        scope TEXT PRIMARY KEY CHECK(length(scope)=64),
        registry TEXT NOT NULL CHECK(length(registry)=64),
        destination TEXT NOT NULL CHECK(length(destination)=64),
        revision TEXT NOT NULL CHECK(length(revision)=64),
        expires_at INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS session_route_preferences_expiry
        ON session_route_preferences(expires_at,scope);",
    )
}

pub(super) fn load(
    database: &Database,
    scope: &str,
    now: u64,
) -> Result<Option<Preference>, String> {
    let connection = database.connect()?;
    connection.exec("PRAGMA busy_timeout=100;")?;
    let mut query = connection.prepare("SELECT registry,destination,revision FROM session_route_preferences WHERE scope=? AND expires_at>?")?;
    query.bind_text(1, scope)?;
    query.bind_i64(2, now as i64)?;
    Ok((query.step()? == SQLITE_ROW).then(|| Preference {
        registry: query.text(0),
        destination: query.text(1),
        revision: query.text(2),
    }))
}

pub(super) fn save(
    database: &Database,
    scope: &str,
    observed: Option<&Preference>,
    registry: &str,
    destination: &str,
    now: u64,
) -> Result<(), String> {
    let connection = database.connect()?;
    connection.exec("PRAGMA busy_timeout=100; BEGIN IMMEDIATE;")?;
    let result = (|| {
        let revision = sha256_hex(secure_random::secret()?.as_bytes());
        let sql = if observed.is_some() {
            "UPDATE session_route_preferences SET registry=?1,destination=?2,revision=?3,expires_at=?4 WHERE scope=?5 AND revision=?6"
        } else {
            "INSERT INTO session_route_preferences(registry,destination,revision,expires_at,scope) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(scope) DO UPDATE SET registry=excluded.registry,destination=excluded.destination,revision=excluded.revision,expires_at=excluded.expires_at WHERE session_route_preferences.expires_at<=?6"
        };
        let mut update = connection.prepare(sql)?;
        update.bind_text(1, registry)?;
        update.bind_text(2, destination)?;
        update.bind_text(3, &revision)?;
        update.bind_i64(4, now.saturating_add(TTL) as i64)?;
        update.bind_text(5, scope)?;
        if let Some(observed) = observed {
            update.bind_text(6, &observed.revision)?;
        } else {
            update.bind_i64(6, now as i64)?;
        }
        update.step()?;
        drop(update);
        if observed.is_none() {
            let mut prune =
                connection.prepare("DELETE FROM session_route_preferences WHERE expires_at<=?")?;
            prune.bind_i64(1, now as i64)?;
            prune.done()?;
            drop(prune);
            connection.exec(&format!("DELETE FROM session_route_preferences WHERE scope IN (
                SELECT scope FROM session_route_preferences ORDER BY expires_at DESC,scope DESC LIMIT -1 OFFSET {MAX_ROWS}
            );"))?;
        }
        connection.exec("COMMIT;")
    })();
    if result.is_err() {
        let _ = connection.exec("ROLLBACK;");
    }
    result
}
