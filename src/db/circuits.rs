use crate::*;

impl Database {
    pub(crate) fn load_capability_limit(&self, key: &RouteKey) -> Result<Option<u64>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT max_output_tokens FROM route_capability_limits WHERE provider_id=? AND upstream_model=?",
        )?;
        statement.bind_text(1, &key.0)?;
        statement.bind_text(2, &key.1)?;
        if statement.step()? == SQLITE_ROW {
            Ok(Some(statement.integer(0).max(1) as u64))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn upsert_capability_limit(&self, key: &RouteKey, limit: u64) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO route_capability_limits(provider_id,upstream_model,max_output_tokens,updated_at) VALUES(?,?,?,?) ON CONFLICT(provider_id,upstream_model) DO UPDATE SET max_output_tokens=MIN(route_capability_limits.max_output_tokens,excluded.max_output_tokens),updated_at=excluded.updated_at",
        )?;
        statement.bind_text(1, &key.0)?;
        statement.bind_text(2, &key.1)?;
        statement.bind_i64(3, limit as i64)?;
        statement.bind_i64(4, unix_seconds() as i64)?;
        statement.done()
    }
    pub(crate) fn load_route_circuits(&self) -> Result<HashMap<RouteKey, RouteCircuit>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT provider_id,upstream_model,open_until,failures,last_status,last_error,updated_at,failure_class,recovery_at FROM route_circuit_breakers",
        )?;
        let mut circuits = HashMap::new();
        while statement.step()? == SQLITE_ROW {
            circuits.insert(
                (statement.text(0), statement.text(1)),
                RouteCircuit {
                    open_until: statement.integer(2).max(0) as u64,
                    updated_at: statement.integer(6).max(0) as u64,
                    probe_inflight: false,
                    failures: statement.integer(3).max(0) as u64,
                    last_status: statement.integer(4).clamp(0, u16::MAX as i64) as u16,
                    last_error: statement.text(5),
                    failure_class: RouteFailureClass::from_str(&statement.text(7)),
                    recovery_at: (statement.integer(8) > 0).then(|| statement.integer(8) as u64),
                },
            );
        }
        Ok(circuits)
    }
}
