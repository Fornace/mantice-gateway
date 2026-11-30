use crate::{Database, SQLITE_ROW};

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS admin_sessions(
           session_hash TEXT PRIMARY KEY,
           username TEXT NOT NULL,
           expires_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS admin_sessions_expiry_idx
           ON admin_sessions(expires_at)",
    )
}

impl Database {
    pub(crate) fn store_admin_session(
        &self,
        hash: &str,
        username: &str,
        expires_at: u64,
    ) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO admin_sessions(session_hash,username,expires_at) VALUES(?,?,?)
             ON CONFLICT(session_hash) DO UPDATE SET
               username=excluded.username,expires_at=excluded.expires_at",
        )?;
        statement.bind_text(1, hash)?;
        statement.bind_text(2, username)?;
        statement.bind_i64(3, expires_at as i64)?;
        statement.done()
    }

    pub fn admin_session_username(&self, hash: &str, now: u64) -> Result<Option<String>, String> {
        let connection = self.connect()?;
        let mut statement = connection
            .prepare("SELECT username,expires_at FROM admin_sessions WHERE session_hash=?")?;
        statement.bind_text(1, hash)?;
        if statement.step()? != SQLITE_ROW {
            return Ok(None);
        }
        let username = statement.text(0);
        let expires_at = statement.integer(1).max(0) as u64;
        drop(statement);
        if expires_at <= now {
            self.delete_admin_session(hash)?;
            return Ok(None);
        }
        Ok(Some(username))
    }

    pub(crate) fn delete_admin_session(&self, hash: &str) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement =
            connection.prepare("DELETE FROM admin_sessions WHERE session_hash=?")?;
        statement.bind_text(1, hash)?;
        statement.done()
    }
}
