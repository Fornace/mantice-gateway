use super::usage_tokens::usage_token_rows;
use crate::*;

impl Database {
    pub(crate) fn record_usage(&self, usage: &UsageEvent) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO usage_events(at,token_hash,provider_id,deployment_id,model,status,latency_ms,input_tokens,cached_input_tokens,output_tokens,cost_usd,batch_id,custom_id,pricing_tier,reasoning_tokens,reasoning_json,accounting_json) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        statement.bind_i64(1, unix_seconds() as i64)?;
        statement.bind_text(2, usage.token_hash.as_deref().unwrap_or(""))?;
        statement.bind_text(3, &usage.provider_id)?;
        statement.bind_text(4, &usage.deployment_id)?;
        statement.bind_text(5, &usage.model)?;
        statement.bind_i64(6, usage.status as i64)?;
        statement.bind_i64(7, usage.latency_ms as i64)?;
        statement.bind_i64(8, usage.input_tokens as i64)?;
        statement.bind_i64(9, usage.cached_input_tokens as i64)?;
        statement.bind_i64(10, usage.output_tokens as i64)?;
        statement.bind_f64(11, usage.cost_usd)?;
        statement.bind_text(12, &usage.metadata.batch_id)?;
        statement.bind_text(13, &usage.metadata.custom_id)?;
        statement.bind_text(14, &usage.metadata.pricing_tier)?;
        if let Some(count) = usage.metadata.reasoning_tokens {
            statement.bind_i64(15, count as i64)?;
        }
        statement.bind_text(16, &usage.metadata.reasoning.encode())?;
        statement.bind_text(17, &usage.metadata.accounting.encode())?;
        statement.done()
    }
    pub(crate) fn record_usage_and_charge(&self, usage: &UsageEvent) -> Result<(), String> {
        self.record_usage_and_charge_with(usage, |_| Ok(()))
    }
    pub(crate) fn record_usage_and_charge_with(
        &self,
        usage: &UsageEvent,
        complete: impl FnOnce(&DbConnection) -> Result<(), String>,
    ) -> Result<(), String> {
        let connection = self.connect()?;
        let sync_full = std::env::var("MANTICE_SYNC_FULL")
            .ok()
            .is_some_and(|value| matches!(value.trim(), "1" | "true" | "yes"));
        if sync_full {
            connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
        } else {
            connection.exec("BEGIN IMMEDIATE")?;
        }
        let result = (|| {
            let mut statement = connection.prepare(
                "INSERT INTO usage_events(at,token_hash,provider_id,deployment_id,model,status,latency_ms,input_tokens,cached_input_tokens,output_tokens,cost_usd,batch_id,custom_id,pricing_tier,reasoning_tokens,reasoning_json,accounting_json) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )?;
            statement.bind_i64(1, unix_seconds() as i64)?;
            statement.bind_text(2, usage.token_hash.as_deref().unwrap_or(""))?;
            statement.bind_text(3, &usage.provider_id)?;
            statement.bind_text(4, &usage.deployment_id)?;
            statement.bind_text(5, &usage.model)?;
            statement.bind_i64(6, usage.status as i64)?;
            statement.bind_i64(7, usage.latency_ms as i64)?;
            statement.bind_i64(8, usage.input_tokens as i64)?;
            statement.bind_i64(9, usage.cached_input_tokens as i64)?;
            statement.bind_i64(10, usage.output_tokens as i64)?;
            statement.bind_f64(11, usage.cost_usd)?;
            statement.bind_text(12, &usage.metadata.batch_id)?;
            statement.bind_text(13, &usage.metadata.custom_id)?;
            statement.bind_text(14, &usage.metadata.pricing_tier)?;
            if let Some(count) = usage.metadata.reasoning_tokens {
                statement.bind_i64(15, count as i64)?;
            }
            statement.bind_text(16, &usage.metadata.reasoning.encode())?;
            statement.bind_text(17, &usage.metadata.accounting.encode())?;
            statement.done()?;
            if let Some(token_hash) = usage.token_hash.as_deref() {
                let mut update = connection.prepare(
                    "UPDATE tokens SET tokens_used=tokens_used+?,spend_usd=spend_usd+? WHERE token_hash=?",
                )?;
                update.bind_i64(
                    1,
                    usage.input_tokens.saturating_add(usage.output_tokens) as i64,
                )?;
                update.bind_f64(2, usage.cost_usd)?;
                update.bind_text(3, token_hash)?;
                update.done()?;

                let mut group_update = connection.prepare(
                    "UPDATE groups SET spend_usd=spend_usd+? WHERE id=(SELECT group_id FROM users WHERE id=(SELECT user_id FROM tokens WHERE token_hash=?))",
                )?;
                group_update.bind_f64(1, usage.cost_usd)?;
                group_update.bind_text(2, token_hash)?;
                group_update.done()?;
            }
            complete(&connection)
        })();
        match result {
            Ok(()) => connection.exec("COMMIT"),
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
    pub(crate) fn total_usage_cost(&self) -> Result<f64, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(if usage_stats_ready(&connection)? {
            "SELECT COALESCE(SUM(cost_usd),0) FROM usage_stats"
        } else {
            "SELECT COALESCE(SUM(cost_usd),0) FROM usage_events"
        })?;
        if statement.step()? == SQLITE_ROW {
            Ok(statement.double(0).max(0.0))
        } else {
            Ok(0.0)
        }
    }
    pub(crate) fn usage_stats_range(
        &self,
        range_key: &str,
        from: Option<u64>,
        to_exclusive: u64,
        include_tokens: bool,
    ) -> Result<Json, String> {
        let connection = self.connect()?;
        connection.exec("BEGIN")?;
        let window = UsageWindow::new(&connection, from, to_exclusive)?;
        let mut keys = vec!["provider_id", "deployment_id", "model", "status"];
        if include_tokens {
            keys.push("token_hash");
        }
        let mut statement = connection.prepare(&usage_totals_sql(&keys))?;
        window.bind(&mut statement)?;
        let mut recorded_requests = 0_u64;
        let mut successes = 0_u64;
        let mut failures = 0_u64;
        let mut latency_ms_total = 0_u64;
        let mut input_tokens = 0_u64;
        let mut cached_input_tokens_total = 0_u64;
        let mut output_tokens = 0_u64;
        let mut cost_usd = 0.0_f64;
        let mut provider_requests = HashMap::<String, u64>::new();
        let mut deployment_requests = HashMap::<String, u64>::new();
        let mut model_requests = HashMap::<String, u64>::new();
        let mut deployment_stats = BTreeMap::<String, DeploymentRangeStats>::new();
        let mut provider_stats = BTreeMap::<String, DeploymentRangeStats>::new();
        let mut token_stats = BTreeMap::<String, DeploymentRangeStats>::new();
        while statement.step()? == SQLITE_ROW {
            let provider_id = statement.text(0);
            let deployment_id = statement.text(1);
            let model = statement.text(2);
            let status = statement.integer(3).clamp(0, u16::MAX as i64) as u16;
            let offset = i32::from(include_tokens);
            let count = statement.integer(4 + offset).max(0) as u64;
            let latency = statement.integer(5 + offset).max(0) as u64;
            let input = statement.integer(6 + offset).max(0) as u64;
            let cached_in = statement.integer(7 + offset).max(0) as u64;
            let output = statement.integer(8 + offset).max(0) as u64;
            let cost = statement.double(9 + offset).max(0.0);
            recorded_requests = recorded_requests.saturating_add(count);
            latency_ms_total = latency_ms_total.saturating_add(latency);
            input_tokens = input_tokens.saturating_add(input);
            cached_input_tokens_total = cached_input_tokens_total.saturating_add(cached_in);
            output_tokens = output_tokens.saturating_add(output);
            cost_usd += cost;
            if include_tokens {
                let token = token_stats.entry(statement.text(4)).or_default();
                token.requests = token.requests.saturating_add(count);
                token.input_tokens = token.input_tokens.saturating_add(input);
                token.cached_input_tokens = token.cached_input_tokens.saturating_add(cached_in);
                token.output_tokens = token.output_tokens.saturating_add(output);
                token.cost_usd += cost;
            }
            if !deployment_id.is_empty() {
                let row = deployment_stats.entry(deployment_id.clone()).or_default();
                if row.provider_id.is_empty() && !provider_id.is_empty() {
                    row.provider_id = provider_id.clone();
                }
                if row.model.is_empty() && !model.is_empty() {
                    row.model = model.clone();
                }
                row.requests = row.requests.saturating_add(count);
                row.latency_ms = row.latency_ms.saturating_add(latency);
                row.input_tokens = row.input_tokens.saturating_add(input);
                row.cached_input_tokens = row.cached_input_tokens.saturating_add(cached_in);
                row.output_tokens = row.output_tokens.saturating_add(output);
                row.cost_usd += cost;
                if (200..300).contains(&status) {
                    row.successes = row.successes.saturating_add(count);
                }
            }
            // The upstream account is the unit an operator tops up or waits on,
            // and provider_id is already grouped by this query. Summing it here
            // keeps the caller from re-deriving it by joining deployment ids
            // against the routing registry, which loses renamed or deleted
            // deployments and costs a second request.
            if !provider_id.is_empty() && provider_id != "none" {
                let row = provider_stats.entry(provider_id.clone()).or_default();
                row.requests = row.requests.saturating_add(count);
                row.latency_ms = row.latency_ms.saturating_add(latency);
                row.input_tokens = row.input_tokens.saturating_add(input);
                row.cached_input_tokens = row.cached_input_tokens.saturating_add(cached_in);
                row.output_tokens = row.output_tokens.saturating_add(output);
                row.cost_usd += cost;
                if (200..300).contains(&status) {
                    row.successes = row.successes.saturating_add(count);
                }
            }
            if (200..300).contains(&status) {
                successes = successes.saturating_add(count);
                if !provider_id.is_empty() && provider_id != "none" {
                    *provider_requests.entry(provider_id).or_default() += count;
                }
                if !deployment_id.is_empty() {
                    *deployment_requests.entry(deployment_id).or_default() += count;
                }
                if !model.is_empty() {
                    *model_requests.entry(model).or_default() += count;
                }
            } else {
                failures = failures.saturating_add(count);
            }
        }
        drop(statement);
        let token_rows = if include_tokens {
            usage_token_rows(&connection, token_stats)?
        } else {
            Json::Null
        };
        connection.exec("COMMIT")?;
        let counts_json = |counts: HashMap<String, u64>| {
            Json::Object(
                counts
                    .into_iter()
                    .map(|(key, count)| (key, Json::number(count)))
                    .collect(),
            )
        };
        Ok(object([
            (
                "range",
                object([
                    ("key", Json::string(range_key)),
                    ("from", from.map(Json::number).unwrap_or(Json::Null)),
                    ("to_exclusive", Json::number(to_exclusive)),
                ]),
            ),
            ("recorded_requests", Json::number(recorded_requests)),
            ("successes", Json::number(successes)),
            ("failures", Json::number(failures)),
            ("latency_ms_total", Json::number(latency_ms_total)),
            (
                "average_latency_ms",
                Json::number(latency_ms_total.checked_div(recorded_requests).unwrap_or(0)),
            ),
            ("input_tokens", Json::number(input_tokens)),
            (
                "cached_input_tokens",
                Json::number(cached_input_tokens_total),
            ),
            ("output_tokens", Json::number(output_tokens)),
            ("cost_usd", Json::number(round_usd(cost_usd))),
            ("token_stats", token_rows),
            ("provider_requests", counts_json(provider_requests)),
            ("deployment_requests", counts_json(deployment_requests)),
            ("model_requests", counts_json(model_requests)),
            (
                "provider_stats",
                Json::Object(
                    provider_stats
                        .into_iter()
                        .map(|(id, row)| (id, row.to_json()))
                        .collect(),
                ),
            ),
            (
                "deployment_stats",
                Json::Object(
                    deployment_stats
                        .into_iter()
                        .map(|(id, row)| (id, row.to_json()))
                        .collect(),
                ),
            ),
            (
                "coverage",
                object([
                    ("terminal_events", Json::string("best_effort")),
                    ("failovers", Json::Bool(false)),
                    ("deployment_failures", Json::Bool(false)),
                ]),
            ),
        ]))
    }
}
