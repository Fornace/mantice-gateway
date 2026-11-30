use crate::{Database, SQLITE_ROW};

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS pending_injects(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           command TEXT NOT NULL
         )",
    )
}

impl Database {
    pub(crate) fn enqueue_inject(&self, command: &str) -> Result<u64, String> {
        let connection = self.connect()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut insert =
                connection.prepare("INSERT INTO pending_injects(command) VALUES(?)")?;
            insert.bind_text(1, command)?;
            insert.done()?;
            let mut count = connection.prepare("SELECT COUNT(*) FROM pending_injects")?;
            if count.step()? != SQLITE_ROW {
                return Err("pending inject count was unavailable".to_string());
            }
            Ok(count.integer(0).max(0) as u64)
        })();
        finish(connection, result)
    }

    pub(crate) fn take_pending_inject(&self) -> Result<Option<String>, String> {
        let connection = self.connect()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut select =
                connection.prepare("SELECT id,command FROM pending_injects ORDER BY id LIMIT 1")?;
            if select.step()? != SQLITE_ROW {
                return Ok(None);
            }
            let id = select.integer(0);
            let command = select.text(1);
            drop(select);
            let mut delete = connection.prepare("DELETE FROM pending_injects WHERE id=?")?;
            delete.bind_i64(1, id)?;
            delete.done()?;
            Ok(Some(command))
        })();
        finish(connection, result)
    }
}

fn finish<T>(connection: crate::DbConnection, result: Result<T, String>) -> Result<T, String> {
    match result {
        Ok(value) => {
            connection.exec("COMMIT")?;
            Ok(value)
        }
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}
