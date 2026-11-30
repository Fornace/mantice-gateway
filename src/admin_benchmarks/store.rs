use super::*;

const RUN_COLUMNS: &str = "id,suite,model,status,progress_current,progress_total,config_json,result_json,error,created_at,updated_at,source_run_id,archived_at";
const RESTART_ERROR: &str = "gateway restarted before benchmark run completed";

#[derive(Clone, Debug)]
pub(crate) struct StoredBenchmarkRun {
    pub(crate) id: String,
    pub(crate) suite: String,
    pub(crate) model: String,
    pub(crate) status: String,
    pub(crate) progress_current: u64,
    pub(crate) progress_total: u64,
    pub(crate) config: Json,
    pub(crate) result: Json,
    pub(crate) error: String,
    pub(crate) created_at: u64,
    pub(crate) updated_at: u64,
    pub(crate) source_run_id: String,
    pub(crate) archived_at: u64,
}

impl StoredBenchmarkRun {
    fn read(statement: &DbStatement) -> Result<Self, String> {
        let id = statement.text(0);
        let parse = |column, name: &str| {
            Json::parse(statement.text(column).as_bytes())
                .map_err(|error| format!("benchmark run {id} has invalid {name}: {error}"))
        };
        let config = parse(6, "config_json")?;
        let result = parse(7, "result_json")?;
        Ok(Self {
            id,
            suite: statement.text(1),
            model: statement.text(2),
            status: statement.text(3),
            progress_current: statement.integer(4).max(0) as u64,
            progress_total: statement.integer(5).max(0) as u64,
            config,
            result,
            error: statement.text(8),
            created_at: statement.integer(9).max(0) as u64,
            updated_at: statement.integer(10).max(0) as u64,
            source_run_id: statement.text(11),
            archived_at: statement.integer(12).max(0) as u64,
        })
    }

    pub(crate) fn is_terminal(&self) -> bool {
        matches!(self.status.as_str(), "succeeded" | "failed")
    }

    pub(crate) fn json(&self) -> Json {
        object([
            ("id", Json::string(&self.id)),
            ("suite", Json::string(&self.suite)),
            ("model", Json::string(&self.model)),
            ("status", Json::string(&self.status)),
            ("progress_current", Json::number(self.progress_current)),
            ("progress_total", Json::number(self.progress_total)),
            ("config", self.config.clone()),
            ("result", self.result.clone()),
            ("error", Json::string(&self.error)),
            ("created_at", Json::number(self.created_at)),
            ("updated_at", Json::number(self.updated_at)),
            (
                "source_run_id",
                if self.source_run_id.is_empty() {
                    Json::Null
                } else {
                    Json::string(&self.source_run_id)
                },
            ),
            ("archived", Json::Bool(self.archived_at > 0)),
            ("archived_at", Json::number(self.archived_at)),
        ])
    }
}

pub(crate) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS benchmark_runs(
          id TEXT PRIMARY KEY,suite TEXT NOT NULL,model TEXT NOT NULL,status TEXT NOT NULL,
          progress_current INTEGER NOT NULL,progress_total INTEGER NOT NULL,config_json TEXT NOT NULL,
          result_json TEXT NOT NULL,error TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL,
          source_run_id TEXT NOT NULL DEFAULT '',archived_at INTEGER NOT NULL DEFAULT 0
        );
        CREATE TABLE IF NOT EXISTS call_batches(
          batch_id TEXT PRIMARY KEY,idempotency_key TEXT NOT NULL UNIQUE,
          owner TEXT NOT NULL,purpose TEXT NOT NULL,suite_id TEXT NOT NULL,
          batch_sha256 TEXT NOT NULL,call_count INTEGER NOT NULL,
          status TEXT NOT NULL,max_concurrency INTEGER NOT NULL,
          routing_revision TEXT NOT NULL,price_evidence_digest TEXT NOT NULL,
          config_json TEXT NOT NULL,created_at INTEGER NOT NULL,updated_at INTEGER NOT NULL
        ); CREATE TABLE IF NOT EXISTS call_batch_attempts(
          receipt_id TEXT PRIMARY KEY,batch_id TEXT NOT NULL,call_id TEXT NOT NULL,
          attempt_no INTEGER NOT NULL,terminal_state TEXT NOT NULL,
          provider_id TEXT NOT NULL,deployment_id TEXT NOT NULL,
          upstream_model TEXT NOT NULL,model_revision TEXT NOT NULL,
          request_sha256 TEXT NOT NULL,response_sha256 TEXT NOT NULL,
          response_bytes INTEGER NOT NULL,http_status INTEGER NOT NULL,
          input_tokens INTEGER NOT NULL,output_tokens INTEGER NOT NULL,
          cost_usd REAL NOT NULL,usage_source TEXT NOT NULL,
          price_evidence_digest TEXT NOT NULL,latency_ms INTEGER NOT NULL,
          started_at INTEGER NOT NULL,finished_at INTEGER NOT NULL,
          error TEXT NOT NULL,executor_commit TEXT NOT NULL
        ); CREATE INDEX IF NOT EXISTS call_batch_attempts_batch_idx ON call_batch_attempts(batch_id,call_id);",
    )?;
    add_column_if_missing(database, "source_run_id", "TEXT NOT NULL DEFAULT ''")?;
    add_column_if_missing(database, "archived_at", "INTEGER NOT NULL DEFAULT 0")?;
    database.exec(
        "CREATE INDEX IF NOT EXISTS benchmark_runs_created_idx ON benchmark_runs(created_at DESC);
         CREATE INDEX IF NOT EXISTS benchmark_runs_archived_idx ON benchmark_runs(archived_at,created_at DESC);",
    )?;
    reconcile_interrupted(database)
}

fn add_column_if_missing(database: &Database, name: &str, definition: &str) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare("PRAGMA table_info(benchmark_runs)")?;
    while statement.step()? == SQLITE_ROW {
        if statement.text(1) == name {
            return Ok(());
        }
    }
    drop(statement);
    connection.exec(&format!(
        "ALTER TABLE benchmark_runs ADD COLUMN {name} {definition}"
    ))
}

fn reconcile_interrupted(database: &Database) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(
        "UPDATE benchmark_runs SET status='failed',error=CASE WHEN error='' THEN ? ELSE error || '; ' || ? END,updated_at=? WHERE status IN ('queued','executing')",
    )?;
    statement.bind_text(1, RESTART_ERROR)?;
    statement.bind_text(2, RESTART_ERROR)?;
    statement.bind_i64(3, unix_seconds() as i64)?;
    statement.done()
}

pub(crate) fn get_run(database: &Database, id: &str) -> Result<Option<StoredBenchmarkRun>, String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(&format!(
        "SELECT {RUN_COLUMNS} FROM benchmark_runs WHERE id=?"
    ))?;
    statement.bind_text(1, id)?;
    if statement.step()? == SQLITE_ROW {
        Ok(Some(StoredBenchmarkRun::read(&statement)?))
    } else {
        Ok(None)
    }
}

pub(crate) fn list_runs(database: &Database, include_archived: bool) -> Result<Json, String> {
    let connection = database.connect()?;
    let sql = if include_archived {
        format!(
            "SELECT {RUN_COLUMNS} FROM benchmark_runs ORDER BY created_at DESC,id DESC LIMIT 100"
        )
    } else {
        format!(
            "SELECT {RUN_COLUMNS} FROM benchmark_runs WHERE archived_at=0 ORDER BY created_at DESC,id DESC LIMIT 100"
        )
    };
    let mut statement = connection.prepare(&sql)?;
    let mut rows = Vec::new();
    while statement.step()? == SQLITE_ROW {
        rows.push(StoredBenchmarkRun::read(&statement)?.json());
    }
    Ok(object([("data", Json::Array(rows))]))
}

pub(crate) fn insert_run(
    database: &Database,
    id: &str,
    config: &BenchmarkRequest,
    source_run_id: Option<&str>,
) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare("INSERT INTO benchmark_runs(id,suite,model,status,progress_current,progress_total,config_json,result_json,error,created_at,updated_at,source_run_id,archived_at) VALUES(?,?,?,'queued',0,?,?,'null','',?,?,?,0)")?;
    let now = unix_seconds() as i64;
    statement.bind_text(1, id)?;
    statement.bind_text(2, &config.suite)?;
    statement.bind_text(3, &config.model)?;
    statement.bind_i64(4, config.total() as i64)?;
    statement.bind_text(5, &config.to_json().encode())?;
    statement.bind_i64(6, now)?;
    statement.bind_i64(7, now)?;
    statement.bind_text(8, source_run_id.unwrap_or(""))?;
    statement.done()
}

pub(crate) fn update_run(
    database: &Database,
    id: &str,
    status: &str,
    current: u64,
    result: &Json,
    error: &str,
) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare("UPDATE benchmark_runs SET status=?,progress_current=?,result_json=?,error=?,updated_at=? WHERE id=? AND status IN ('queued','executing')")?;
    statement.bind_text(1, status)?;
    statement.bind_i64(2, current as i64)?;
    statement.bind_text(3, &result.encode())?;
    statement.bind_text(4, error)?;
    statement.bind_i64(5, unix_seconds() as i64)?;
    statement.bind_text(6, id)?;
    statement.done()
}

pub(crate) fn fail_run_preserving_result(
    database: &Database,
    id: &str,
    error: &str,
) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare("UPDATE benchmark_runs SET status='failed',error=?,updated_at=? WHERE id=? AND status IN ('queued','executing')")?;
    statement.bind_text(1, error)?;
    statement.bind_i64(2, unix_seconds() as i64)?;
    statement.bind_text(3, id)?;
    statement.done()
}

pub(crate) fn set_archived(database: &Database, id: &str, archived: bool) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement =
        connection.prepare("UPDATE benchmark_runs SET archived_at=?,updated_at=? WHERE id=?")?;
    let now = unix_seconds() as i64;
    statement.bind_i64(1, if archived { now.max(1) } else { 0 })?;
    statement.bind_i64(2, now)?;
    statement.bind_text(3, id)?;
    statement.done()
}
