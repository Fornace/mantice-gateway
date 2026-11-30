use super::*;

struct CircuitChange {
    id: u64,
    key: RouteKey,
    action: String,
    circuit: RouteCircuit,
}

pub(super) fn latest_id(database: &Database) -> Result<u64, String> {
    let connection = database.connect()?;
    let mut statement =
        connection.prepare("SELECT COALESCE(MAX(id),0) FROM route_circuit_changes")?;
    if statement.step()? == SQLITE_ROW {
        Ok(statement.integer(0).max(0) as u64)
    } else {
        Ok(0)
    }
}

pub(super) fn spawn(state: Arc<AppState>, mut cursor: u64) {
    let _ = thread::Builder::new()
        .name("mantice-circuit-sync".to_string())
        .spawn(move || {
            while !state.shutting_down.load(Ordering::Relaxed) {
                match load_changes(&state.db, cursor) {
                    Ok(changes) => {
                        if !changes.is_empty() {
                            let mut circuits =
                                state.route_circuits.lock().expect("route circuits lock");
                            for mut change in changes {
                                cursor = cursor.max(change.id);
                                if change.action == "open" {
                                    reconcile_loaded_circuit(
                                        &mut change.circuit,
                                        unix_seconds(),
                                        state.route_throttle_ttl,
                                    );
                                }
                                apply_change(&mut circuits, change);
                            }
                            drop(circuits);
                            emit_circuit_change(&state);
                        }
                        thread::sleep(Duration::from_millis(250));
                    }
                    Err(error) => {
                        eprintln!("route circuit sync failed: {error}");
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
        });
}

fn load_changes(database: &Database, cursor: u64) -> Result<Vec<CircuitChange>, String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(
        "SELECT id,provider_id,upstream_model,action,open_until,failures,last_status,last_error,updated_at,failure_class,recovery_at
         FROM route_circuit_changes WHERE id>? ORDER BY id LIMIT 1000",
    )?;
    statement.bind_i64(1, cursor.min(i64::MAX as u64) as i64)?;
    let mut changes = Vec::new();
    while statement.step()? == SQLITE_ROW {
        changes.push(CircuitChange {
            id: statement.integer(0).max(0) as u64,
            key: (statement.text(1), statement.text(2)),
            action: statement.text(3),
            circuit: RouteCircuit {
                open_until: statement.integer(4).max(0) as u64,
                failures: statement.integer(5).max(0) as u64,
                last_status: statement.integer(6).clamp(0, u16::MAX as i64) as u16,
                last_error: statement.text(7),
                updated_at: statement.integer(8).max(0) as u64,
                probe_inflight: false,
                failure_class: RouteFailureClass::from_str(&statement.text(9)),
                recovery_at: (statement.integer(10) > 0).then(|| statement.integer(10) as u64),
            },
        });
    }
    Ok(changes)
}

fn apply_change(circuits: &mut HashMap<RouteKey, RouteCircuit>, change: CircuitChange) {
    let incoming_generation = (change.circuit.updated_at, change.circuit.failures);
    let current_generation = circuits
        .get(&change.key)
        .map(|circuit| (circuit.updated_at, circuit.failures));
    if current_generation.is_some_and(|generation| generation > incoming_generation) {
        return;
    }
    if change.action == "open" {
        circuits.insert(change.key, change.circuit);
    } else if change.action == "close" {
        circuits.remove(&change.key);
    }
}
