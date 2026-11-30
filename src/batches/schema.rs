use super::*;

pub(crate) fn initialize(db: &Database) -> Result<(), String> {
    // call_batches is initialized by admin_benchmarks first. Keep its PACE columns.
    let connection = db.connect()?;
    connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
    for (name, definition) in [
        ("input_file_id", "TEXT NOT NULL DEFAULT ''"),
        ("endpoint", "TEXT NOT NULL DEFAULT ''"),
        ("output_file_id", "TEXT NOT NULL DEFAULT ''"),
        ("error_file_id", "TEXT NOT NULL DEFAULT ''"),
        ("expires_at", "INTEGER NOT NULL DEFAULT 0"),
        ("terminal_at", "INTEGER NOT NULL DEFAULT 0"),
        ("final_status", "TEXT NOT NULL DEFAULT ''"),
        ("metadata_json", "TEXT NOT NULL DEFAULT 'null'"),
        ("prefer_batch", "INTEGER NOT NULL DEFAULT 0"),
        ("error_json", "TEXT NOT NULL DEFAULT 'null'"),
        ("dispatch_after", "INTEGER NOT NULL DEFAULT 0"),
    ] {
        let mut row =
            connection.prepare("SELECT 1 FROM pragma_table_info('call_batches') WHERE name=?")?;
        row.bind_text(1, name)?;
        let exists = row.step()? == SQLITE_ROW;
        drop(row);
        if !exists {
            connection.exec(&format!(
                "ALTER TABLE call_batches ADD COLUMN {name} {definition}"
            ))?;
        }
    }
    for (name, definition) in [
        ("batch_id", "TEXT NOT NULL DEFAULT ''"),
        ("custom_id", "TEXT NOT NULL DEFAULT ''"),
        ("pricing_tier", "TEXT NOT NULL DEFAULT 'on_demand'"),
        ("reasoning_tokens", "INTEGER"),
        ("reasoning_json", "TEXT NOT NULL DEFAULT 'null'"),
    ] {
        let mut row =
            connection.prepare("SELECT 1 FROM pragma_table_info('usage_events') WHERE name=?")?;
        row.bind_text(1, name)?;
        let exists = row.step()? == SQLITE_ROW;
        drop(row);
        if !exists {
            connection.exec(&format!(
                "ALTER TABLE usage_events ADD COLUMN {name} {definition}"
            ))?;
        }
    }
    connection.exec(
        "CREATE TABLE IF NOT EXISTS batch_files(
          id TEXT PRIMARY KEY,owner TEXT NOT NULL,filename TEXT NOT NULL,purpose TEXT NOT NULL,
          bytes INTEGER NOT NULL,sha256 TEXT NOT NULL,created_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS call_batch_items(
          batch_id TEXT NOT NULL,custom_id TEXT NOT NULL,position INTEGER NOT NULL,request_json TEXT NOT NULL,
          state TEXT NOT NULL DEFAULT 'pending',result_json TEXT NOT NULL DEFAULT 'null',
          started_at INTEGER NOT NULL DEFAULT 0,finished_at INTEGER NOT NULL DEFAULT 0,
          PRIMARY KEY(batch_id,custom_id));
         CREATE INDEX IF NOT EXISTS batch_items_pending ON call_batch_items(batch_id,state,position);
         CREATE INDEX IF NOT EXISTS batch_owner_created ON call_batches(owner,purpose,created_at,batch_id);
         CREATE TABLE IF NOT EXISTS upstream_batches(
          id TEXT PRIMARY KEY,batch_id TEXT NOT NULL,provider_id TEXT NOT NULL,deployment_id TEXT NOT NULL,
          upstream_id TEXT NOT NULL,state TEXT NOT NULL,metadata_json TEXT NOT NULL,updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS call_batch_worker_lease(
          id INTEGER PRIMARY KEY CHECK(id=1),owner TEXT NOT NULL DEFAULT '',until_at INTEGER NOT NULL DEFAULT 0);
         INSERT OR IGNORE INTO call_batch_worker_lease(id) VALUES(1);")?;
    let mut row = connection.prepare(
        "SELECT 1 FROM pragma_table_info(\'call_batch_items\') WHERE name=\'native_job_id\'",
    )?;
    let exists = row.step()? == SQLITE_ROW;
    drop(row);
    if !exists {
        connection.exec(
            "ALTER TABLE call_batch_items ADD COLUMN native_job_id TEXT NOT NULL DEFAULT \'\'",
        )?;
    }
    let mut row = connection.prepare(
        "SELECT 1 FROM pragma_table_info('call_batch_items') WHERE name='dispatch_state'",
    )?;
    let exists = row.step()? == SQLITE_ROW;
    drop(row);
    if !exists {
        // Old processes cannot record dispatch intent. Keep their rows unknown,
        // including claims made while a new candidate is warming.
        connection.exec(
            "ALTER TABLE call_batch_items ADD COLUMN dispatch_state TEXT NOT NULL
             DEFAULT 'legacy_unknown' CHECK(dispatch_state IN ('legacy_unknown','unstarted','started'))",
        )?;
    }
    // Quiescence holds the writer barrier: never scan megabytes of request
    // bodies while blocking response commits and lease renewal.
    connection.exec(
        "CREATE INDEX IF NOT EXISTS batch_inline_running
         ON call_batch_items(dispatch_state) WHERE state='running' AND native_job_id=''",
    )?;
    connection.exec("COMMIT")
}
