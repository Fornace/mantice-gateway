use crate::*;

impl Database {
    pub(crate) fn new(path: String) -> Result<Self, String> {
        let database = Self {
            path: Arc::new(path),
        };
        // auto_vacuum takes effect only on a new database (or after VACUUM); it
        // lets usage retention give pruned pages back to the filesystem.
        database.exec("PRAGMA auto_vacuum=INCREMENTAL; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS routing_provider_accounts(id TEXT PRIMARY KEY,json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS routing_deployments(id TEXT PRIMARY KEY,json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS routing_model_groups(name TEXT PRIMARY KEY,json TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS routing_aliases(alias TEXT PRIMARY KEY,target TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS routing_fallbacks(source TEXT NOT NULL,position INTEGER NOT NULL,target TEXT NOT NULL,PRIMARY KEY(source,position));
             CREATE TABLE IF NOT EXISTS routing_discovery_inventory(provider_id TEXT NOT NULL,model_id TEXT NOT NULL,discovered_at INTEGER NOT NULL,PRIMARY KEY(provider_id,model_id));
             CREATE TABLE IF NOT EXISTS provider_model_capabilities(provider_id TEXT NOT NULL,model_id TEXT NOT NULL,reasoning TEXT NOT NULL,PRIMARY KEY(provider_id,model_id));
             CREATE TABLE IF NOT EXISTS route_capability_limits(provider_id TEXT NOT NULL,upstream_model TEXT NOT NULL,max_output_tokens INTEGER NOT NULL,updated_at INTEGER NOT NULL,PRIMARY KEY(provider_id,upstream_model));
             CREATE TABLE IF NOT EXISTS route_circuit_breakers(provider_id TEXT NOT NULL,upstream_model TEXT NOT NULL,open_until INTEGER NOT NULL,failures INTEGER NOT NULL,last_status INTEGER NOT NULL,last_error TEXT NOT NULL,updated_at INTEGER NOT NULL,failure_class TEXT NOT NULL DEFAULT 'upstream_other',recovery_at INTEGER,PRIMARY KEY(provider_id,upstream_model));
             CREATE TABLE IF NOT EXISTS users(id TEXT PRIMARY KEY,name TEXT NOT NULL,plan TEXT NOT NULL,created_at INTEGER NOT NULL,deleted_at INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS groups(id TEXT PRIMARY KEY,name TEXT NOT NULL,description TEXT NOT NULL DEFAULT '',allowed_models TEXT NOT NULL DEFAULT '[]',max_budget_usd REAL NOT NULL DEFAULT 0,spend_usd REAL NOT NULL DEFAULT 0,budget_window_seconds INTEGER NOT NULL DEFAULT 2592000,budget_reset_at INTEGER NOT NULL DEFAULT 0,request_limit INTEGER NOT NULL DEFAULT 0,requests_used INTEGER NOT NULL DEFAULT 0,created_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS tokens(token_hash TEXT PRIMARY KEY,user_id TEXT NOT NULL,label TEXT NOT NULL,request_limit INTEGER NOT NULL,token_limit INTEGER NOT NULL,requests_used INTEGER NOT NULL,tokens_used INTEGER NOT NULL,window_start INTEGER NOT NULL,window_seconds INTEGER NOT NULL,expires_at INTEGER NOT NULL,enabled INTEGER NOT NULL,deleted_at INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS usage_events(id INTEGER PRIMARY KEY AUTOINCREMENT,at INTEGER NOT NULL,token_hash TEXT,provider_id TEXT,model TEXT,status INTEGER,latency_ms INTEGER,input_tokens INTEGER,output_tokens INTEGER);
             CREATE INDEX IF NOT EXISTS usage_events_at_idx ON usage_events(at);")?;
        let _ = database
            .exec("ALTER TABLE tokens ADD COLUMN allowed_models TEXT NOT NULL DEFAULT '[]'");
        let _ =
            database.exec("ALTER TABLE tokens ADD COLUMN max_budget_usd REAL NOT NULL DEFAULT 0");
        let _ = database.exec("ALTER TABLE tokens ADD COLUMN spend_usd REAL NOT NULL DEFAULT 0");
        let _ = database
            .exec("ALTER TABLE tokens ADD COLUMN budget_window_seconds INTEGER NOT NULL DEFAULT 0");
        let _ = database
            .exec("ALTER TABLE tokens ADD COLUMN budget_reset_at INTEGER NOT NULL DEFAULT 0");
        let _ = database
            .exec("ALTER TABLE usage_events ADD COLUMN deployment_id TEXT NOT NULL DEFAULT ''");
        let _ =
            database.exec("ALTER TABLE usage_events ADD COLUMN cost_usd REAL NOT NULL DEFAULT 0");
        let _ = database.exec(
            "ALTER TABLE usage_events ADD COLUMN cached_input_tokens INTEGER NOT NULL DEFAULT 0",
        );
        let _ = database.exec("ALTER TABLE users ADD COLUMN group_id TEXT DEFAULT NULL");
        ensure_column(
            &database,
            "SELECT 1 FROM pragma_table_info('users') WHERE name='deleted_at'",
            "ALTER TABLE users ADD COLUMN deleted_at INTEGER NOT NULL DEFAULT 0",
        )?;
        ensure_column(
            &database,
            "SELECT 1 FROM pragma_table_info('tokens') WHERE name='deleted_at'",
            "ALTER TABLE tokens ADD COLUMN deleted_at INTEGER NOT NULL DEFAULT 0",
        )?;
        database.exec(
            "CREATE INDEX IF NOT EXISTS users_group_idx ON users(group_id,deleted_at);
             CREATE INDEX IF NOT EXISTS tokens_user_idx ON tokens(user_id,deleted_at);",
        )?;
        let _ = database.exec(
            "ALTER TABLE route_circuit_breakers ADD COLUMN failure_class TEXT NOT NULL DEFAULT 'upstream_other'",
        );
        let _ = database
            .exec("ALTER TABLE route_circuit_breakers ADD COLUMN recovery_at INTEGER DEFAULT NULL");
        ensure_column(
            &database,
            "SELECT 1 FROM pragma_table_info('usage_events') WHERE name='accounting_json'",
            "ALTER TABLE usage_events ADD COLUMN accounting_json TEXT NOT NULL DEFAULT '{}'",
        )?;
        initialize_usage_stats(&database)?;
        route_failure_events::initialize(&database)?;
        session_recovery::initialize(&database)?;
        gemini_signatures::initialize(&database)?;
        response_jobs::initialize(&database)?;
        task_journal::initialize(&database)?;
        admin_sessions::initialize(&database)?;
        favilla_connect::initialize(&database)?;
        plugin::active_plugin().on_db_open(&database)?;
        pending_injects::initialize(&database)?;
        admin_tokens::initialize(&database)?;
        admin_benchmarks::initialize(&database)?;
        batches::initialize(&database)?;
        provider_adapter_admin::initialize(&database)?;
        initialize_model_intelligence(&database)?;
        Ok(database)
    }
    pub fn connect(&self) -> Result<DbConnection, String> {
        DbConnection::open(&self.path)
    }
    pub fn exec(&self, sql: &str) -> Result<(), String> {
        self.connect()?.exec(sql)
    }
}

fn ensure_column(database: &Database, query: &str, migration: &str) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(query)?;
    if statement.step()? != SQLITE_ROW {
        drop(statement);
        drop(connection);
        database.exec(migration)?;
    }
    Ok(())
}
