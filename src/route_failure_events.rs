use super::*;

pub struct CircuitTrigger<'a> {
    pub token_hash: Option<&'a str>,
    pub request_id: &'a str,
    pub deployment_id: &'a str,
    pub requested_model: &'a str,
    pub attempt: u64,
    pub failover_depth: u64,
    pub transport_code: i64,
    pub reason: &'a str,
}

#[derive(Clone)]
struct OwnedTrigger {
    token_hash: String,
    request_id: String,
    deployment_id: String,
    requested_model: String,
    attempt: u64,
    failover_depth: u64,
    transport_code: i64,
    reason: String,
}

struct PersistJob {
    key: RouteKey,
    circuit: RouteCircuit,
    status: u16,
    trigger: OwnedTrigger,
}

enum CircuitJob {
    Open(PersistJob),
    Close(RouteKey, RouteCircuit),
}

pub(super) struct CircuitWriter {
    sender: mpsc::SyncSender<CircuitJob>,
}

impl CircuitWriter {
    pub(super) fn new(database: Database) -> Result<Self, String> {
        let (sender, receiver) = mpsc::sync_channel(4_096);
        thread::Builder::new()
            .name("mantice-circuit-writer".to_string())
            .spawn(move || {
                while let Ok(job) = receiver.recv() {
                    let result = match job {
                        CircuitJob::Open(job) => persist_open(
                            &database,
                            &job.key,
                            &job.circuit,
                            job.status,
                            &job.trigger,
                        ),
                        CircuitJob::Close(key, circuit) => persist_close(&database, &key, &circuit),
                    };
                    if let Err(error) = result {
                        eprintln!("persist route circuit state failed: {error}");
                    }
                }
            })
            .map_err(|error| format!("spawn circuit writer: {error}"))?;
        Ok(Self { sender })
    }

    pub(super) fn enqueue(
        &self,
        key: &RouteKey,
        circuit: &RouteCircuit,
        status: u16,
        trigger: CircuitTrigger<'_>,
    ) {
        let job = PersistJob {
            key: key.clone(),
            circuit: circuit.clone(),
            status,
            trigger: OwnedTrigger {
                token_hash: trigger.token_hash.unwrap_or("").to_string(),
                request_id: trigger.request_id.to_string(),
                deployment_id: trigger.deployment_id.to_string(),
                requested_model: trigger.requested_model.to_string(),
                attempt: trigger.attempt,
                failover_depth: trigger.failover_depth,
                transport_code: trigger.transport_code,
                reason: trigger.reason.to_string(),
            },
        };
        if let Err(error) = self.sender.try_send(CircuitJob::Open(job)) {
            eprintln!("route circuit persistence queue unavailable: {error}");
        }
    }

    pub(super) fn close(&self, key: &RouteKey, circuit: &RouteCircuit) {
        if let Err(error) = self
            .sender
            .try_send(CircuitJob::Close(key.clone(), circuit.clone()))
        {
            eprintln!("route circuit close queue unavailable: {error}");
        }
    }
}

pub(super) fn initialize(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS route_failure_events(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           at INTEGER NOT NULL,
           request_id TEXT NOT NULL,
           token_hash TEXT NOT NULL,
           provider_id TEXT NOT NULL,
           deployment_id TEXT NOT NULL,
           requested_model TEXT NOT NULL,
           upstream_model TEXT NOT NULL,
           attempt INTEGER NOT NULL,
           failover_depth INTEGER NOT NULL,
           status INTEGER NOT NULL,
           transport_code INTEGER NOT NULL,
           reason TEXT NOT NULL,
           opened_until INTEGER NOT NULL,
           failure_class TEXT NOT NULL DEFAULT 'upstream_other',
           recovery_at INTEGER
         );
         CREATE INDEX IF NOT EXISTS route_failure_events_at_idx
           ON route_failure_events(at);
         CREATE INDEX IF NOT EXISTS route_failure_events_token_at_idx
           ON route_failure_events(token_hash,at);
         CREATE INDEX IF NOT EXISTS route_failure_events_route_at_idx
           ON route_failure_events(provider_id,upstream_model,at);
         CREATE TABLE IF NOT EXISTS route_circuit_changes(
           id INTEGER PRIMARY KEY AUTOINCREMENT,
           provider_id TEXT NOT NULL,
           upstream_model TEXT NOT NULL,
           action TEXT NOT NULL,
           open_until INTEGER NOT NULL,
           failures INTEGER NOT NULL,
           last_status INTEGER NOT NULL,
           last_error TEXT NOT NULL,
           updated_at INTEGER NOT NULL,
           failure_class TEXT NOT NULL DEFAULT 'upstream_other',
           recovery_at INTEGER
         );",
    )?;
    let _ = database.exec(
        "ALTER TABLE route_failure_events ADD COLUMN failure_class TEXT NOT NULL DEFAULT 'upstream_other'",
    );
    let _ = database.exec("ALTER TABLE route_failure_events ADD COLUMN recovery_at INTEGER");
    let _ = database.exec(
        "ALTER TABLE route_circuit_changes ADD COLUMN failure_class TEXT NOT NULL DEFAULT 'upstream_other'",
    );
    let _ = database.exec("ALTER TABLE route_circuit_changes ADD COLUMN recovery_at INTEGER");
    Ok(())
}

fn persist_open(
    database: &Database,
    key: &RouteKey,
    circuit: &RouteCircuit,
    status: u16,
    trigger: &OwnedTrigger,
) -> Result<(), String> {
    let connection = database.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut circuit_statement = connection.prepare(
            "INSERT INTO route_circuit_breakers(provider_id,upstream_model,open_until,failures,last_status,last_error,updated_at,failure_class,recovery_at) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(provider_id,upstream_model) DO UPDATE SET open_until=excluded.open_until,failures=excluded.failures,last_status=excluded.last_status,last_error=excluded.last_error,updated_at=excluded.updated_at,failure_class=excluded.failure_class,recovery_at=excluded.recovery_at",
        )?;
        circuit_statement.bind_text(1, &key.0)?;
        circuit_statement.bind_text(2, &key.1)?;
        circuit_statement.bind_i64(3, circuit.open_until as i64)?;
        circuit_statement.bind_i64(4, circuit.failures as i64)?;
        circuit_statement.bind_i64(5, circuit.last_status as i64)?;
        circuit_statement.bind_text(6, &circuit.last_error)?;
        circuit_statement.bind_i64(7, circuit.updated_at as i64)?;
        circuit_statement.bind_text(8, circuit.failure_class.as_str())?;
        circuit_statement.bind_i64(9, circuit.recovery_at.unwrap_or(0) as i64)?;
        circuit_statement.done()?;

        let mut event = connection.prepare(
            "INSERT INTO route_failure_events(at,request_id,token_hash,provider_id,deployment_id,requested_model,upstream_model,attempt,failover_depth,status,transport_code,reason,opened_until,failure_class,recovery_at) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        event.bind_i64(1, circuit.updated_at as i64)?;
        event.bind_text(2, &trigger.request_id)?;
        event.bind_text(3, &trigger.token_hash)?;
        event.bind_text(4, &key.0)?;
        event.bind_text(5, &trigger.deployment_id)?;
        event.bind_text(6, &trigger.requested_model)?;
        event.bind_text(7, &key.1)?;
        event.bind_i64(8, trigger.attempt as i64)?;
        event.bind_i64(9, trigger.failover_depth as i64)?;
        event.bind_i64(10, status as i64)?;
        event.bind_i64(11, trigger.transport_code)?;
        event.bind_text(12, &trigger.reason)?;
        event.bind_i64(13, circuit.open_until as i64)?;
        event.bind_text(14, circuit.failure_class.as_str())?;
        event.bind_i64(15, circuit.recovery_at.unwrap_or(0) as i64)?;
        event.done()?;
        insert_change(&connection, key, circuit, "open")
    })();
    match result {
        Ok(()) => connection.exec("COMMIT"),
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}

fn persist_close(
    database: &Database,
    key: &RouteKey,
    circuit: &RouteCircuit,
) -> Result<(), String> {
    let connection = database.connect()?;
    connection.exec("BEGIN IMMEDIATE")?;
    let result = (|| {
        let mut statement = connection.prepare(
            "DELETE FROM route_circuit_breakers WHERE provider_id=? AND upstream_model=?",
        )?;
        statement.bind_text(1, &key.0)?;
        statement.bind_text(2, &key.1)?;
        statement.done()?;
        insert_change(&connection, key, circuit, "close")
    })();
    match result {
        Ok(()) => connection.exec("COMMIT"),
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            Err(error)
        }
    }
}

fn insert_change(
    connection: &DbConnection,
    key: &RouteKey,
    circuit: &RouteCircuit,
    action: &str,
) -> Result<(), String> {
    let mut statement = connection.prepare(
        "INSERT INTO route_circuit_changes(provider_id,upstream_model,action,open_until,failures,last_status,last_error,updated_at,failure_class,recovery_at) VALUES(?,?,?,?,?,?,?,?,?,?)",
    )?;
    statement.bind_text(1, &key.0)?;
    statement.bind_text(2, &key.1)?;
    statement.bind_text(3, action)?;
    statement.bind_i64(4, circuit.open_until as i64)?;
    statement.bind_i64(5, circuit.failures as i64)?;
    statement.bind_i64(6, circuit.last_status as i64)?;
    statement.bind_text(7, &circuit.last_error)?;
    statement.bind_i64(8, circuit.updated_at as i64)?;
    statement.bind_text(9, circuit.failure_class.as_str())?;
    statement.bind_i64(10, circuit.recovery_at.unwrap_or(0) as i64)?;
    statement.done()
}
