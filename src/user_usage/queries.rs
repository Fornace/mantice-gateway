use super::*;

pub(super) struct UserRecord {
    pub id: String,
    pub name: String,
    pub plan: String,
    pub group_id: Option<String>,
    pub created_at: u64,
}

pub(super) struct RecentCircuitEvent {
    pub at: u64,
    pub request_id: String,
    pub token_hash: String,
    pub provider_id: String,
    pub deployment_id: String,
    pub requested_model: String,
    pub upstream_model: String,
    pub attempt: u64,
    pub failover_depth: u64,
    pub status: u64,
    pub transport_code: u64,
    pub reason: String,
    pub opened_until: u64,
}

fn window_clause(from: Option<u64>) -> &'static str {
    if from.is_some() {
        "at>=? AND at<?"
    } else {
        "at<?"
    }
}

fn bind_window(
    statement: &mut DbStatement,
    from: Option<u64>,
    to_exclusive: u64,
) -> Result<(), String> {
    if let Some(from) = from {
        statement.bind_i64(1, from as i64)?;
        statement.bind_i64(2, to_exclusive as i64)
    } else {
        statement.bind_i64(1, to_exclusive as i64)
    }
}

pub(super) fn load_users(connection: &DbConnection) -> Result<Vec<UserRecord>, String> {
    let mut statement = connection.prepare(
        "SELECT id,name,plan,group_id,created_at FROM users WHERE deleted_at=0 ORDER BY name,id",
    )?;
    let mut users = Vec::new();
    while statement.step()? == SQLITE_ROW {
        users.push(UserRecord {
            id: statement.text(0),
            name: statement.text(1),
            plan: statement.text(2),
            group_id: match statement.text(3) {
                value if value.is_empty() => None,
                value => Some(value),
            },
            created_at: statement.integer(4).max(0) as u64,
        });
    }
    Ok(users)
}

pub(super) fn load_user_names(
    connection: &DbConnection,
) -> Result<HashMap<String, String>, String> {
    let mut statement = connection.prepare("SELECT id,name FROM users")?;
    let mut names = HashMap::new();
    while statement.step()? == SQLITE_ROW {
        names.insert(statement.text(0), statement.text(1));
    }
    Ok(names)
}

pub(super) fn load_tokens(
    connection: &DbConnection,
    active_only: bool,
) -> Result<HashMap<String, TokenQuota>, String> {
    let suffix = if active_only {
        " WHERE deleted_at=0"
    } else {
        ""
    };
    let mut statement = connection.prepare(&format!(
        "SELECT token_hash,user_id,label,allowed_models,request_limit,token_limit,requests_used,tokens_used,window_start,window_seconds,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,expires_at,enabled FROM tokens{suffix}"
    ))?;
    let mut tokens = HashMap::new();
    while statement.step()? == SQLITE_ROW {
        tokens.insert(
            statement.text(0),
            TokenQuota {
                user_id: statement.text(1),
                label: statement.text(2),
                allowed_models: parse_allowed_models(&statement.text(3))?,
                request_limit: statement.integer(4).max(0) as u64,
                token_limit: statement.integer(5).max(0) as u64,
                requests_used: statement.integer(6).max(0) as u64,
                tokens_used: statement.integer(7).max(0) as u64,
                window_start: statement.integer(8).max(0) as u64,
                window_seconds: statement.integer(9).max(1) as u64,
                max_budget_usd: statement.double(10).max(0.0),
                spend_usd: statement.double(11).max(0.0),
                budget_window_seconds: statement.integer(12).max(0) as u64,
                budget_reset_at: statement.integer(13).max(0) as u64,
                expires_at: statement.integer(14).max(0) as u64,
                enabled: statement.integer(15) != 0,
            },
        );
    }
    Ok(tokens)
}

pub(super) fn load_activity(
    connection: &DbConnection,
    from: Option<u64>,
    to_exclusive: u64,
) -> Result<HashMap<String, Activity>, String> {
    let window = UsageWindow::new(connection, from, to_exclusive)?;
    let mut usage = connection.prepare(&usage_totals_sql(&[
        "token_hash",
        "provider_id",
        "model",
        "status",
    ]))?;
    window.bind(&mut usage)?;
    let mut activity = HashMap::<String, Activity>::new();
    while usage.step()? == SQLITE_ROW {
        let token_hash = usage.text(0);
        let provider = usage.text(1);
        let model = usage.text(2);
        let status = usage.integer(3).clamp(0, u16::MAX as i64) as u16;
        let count = usage.integer(4).max(0) as u64;
        let row = activity.entry(token_hash).or_default();
        row.recorded_requests = row.recorded_requests.saturating_add(count);
        if (200..300).contains(&status) {
            row.successes = row.successes.saturating_add(count);
            if !provider.is_empty() && provider != "none" {
                *row.provider_requests.entry(provider).or_default() += count;
            }
            if !model.is_empty() {
                *row.model_requests.entry(model).or_default() += count;
            }
        } else {
            row.failures = row.failures.saturating_add(count);
        }
        row.latency_ms = row
            .latency_ms
            .saturating_add(usage.integer(5).max(0) as u64);
        row.input_tokens = row
            .input_tokens
            .saturating_add(usage.integer(6).max(0) as u64);
        row.output_tokens = row
            .output_tokens
            .saturating_add(usage.integer(8).max(0) as u64);
        row.cost_usd += usage.double(9).max(0.0);
        row.last_seen_at = row.last_seen_at.max(usage.integer(10).max(0) as u64);
    }

    let circuit_sql = format!(
        "SELECT token_hash,provider_id,requested_model,reason,COUNT(*),MAX(at) FROM route_failure_events WHERE {} GROUP BY token_hash,provider_id,requested_model,reason",
        window_clause(from)
    );
    let mut circuits = connection.prepare(&circuit_sql)?;
    bind_window(&mut circuits, from, to_exclusive)?;
    while circuits.step()? == SQLITE_ROW {
        let row = activity.entry(circuits.text(0)).or_default();
        let count = circuits.integer(4).max(0) as u64;
        row.circuit_open_events = row.circuit_open_events.saturating_add(count);
        row.last_circuit_at = row.last_circuit_at.max(circuits.integer(5).max(0) as u64);
        *row.circuit_provider_events
            .entry(circuits.text(1))
            .or_default() += count;
        *row.circuit_model_events
            .entry(circuits.text(2))
            .or_default() += count;
        *row.circuit_reasons.entry(circuits.text(3)).or_default() += count;
    }

    let trigger_sql = format!(
        "SELECT token_hash,COUNT(DISTINCT request_id) FROM route_failure_events WHERE {} GROUP BY token_hash",
        window_clause(from)
    );
    let mut triggers = connection.prepare(&trigger_sql)?;
    bind_window(&mut triggers, from, to_exclusive)?;
    while triggers.step()? == SQLITE_ROW {
        activity
            .entry(triggers.text(0))
            .or_default()
            .circuit_triggering_requests = triggers.integer(1).max(0) as u64;
    }
    Ok(activity)
}

pub(super) fn recent_circuit_events(
    connection: &DbConnection,
    from: Option<u64>,
    to_exclusive: u64,
) -> Result<Vec<RecentCircuitEvent>, String> {
    let sql = format!(
        "SELECT at,request_id,token_hash,provider_id,deployment_id,requested_model,upstream_model,attempt,failover_depth,status,transport_code,reason,opened_until FROM route_failure_events WHERE {} ORDER BY at DESC,id DESC LIMIT 100",
        window_clause(from)
    );
    let mut statement = connection.prepare(&sql)?;
    bind_window(&mut statement, from, to_exclusive)?;
    let mut rows = Vec::new();
    while statement.step()? == SQLITE_ROW {
        rows.push(RecentCircuitEvent {
            at: statement.integer(0).max(0) as u64,
            request_id: statement.text(1),
            token_hash: statement.text(2),
            provider_id: statement.text(3),
            deployment_id: statement.text(4),
            requested_model: statement.text(5),
            upstream_model: statement.text(6),
            attempt: statement.integer(7).max(0) as u64,
            failover_depth: statement.integer(8).max(0) as u64,
            status: statement.integer(9).max(0) as u64,
            transport_code: statement.integer(10).max(0) as u64,
            reason: statement.text(11),
            opened_until: statement.integer(12).max(0) as u64,
        });
    }
    Ok(rows)
}
