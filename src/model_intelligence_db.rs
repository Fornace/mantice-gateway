use crate::*;
/* Persistence and admin surface for model intelligence: settings storage, the
card-inventory and version-bump tables, the on-demand run endpoint, and the
auto_version_bump flag carried on the routing document. */

pub(crate) fn initialize_model_intelligence(database: &Database) -> Result<(), String> {
    database.exec(
        "CREATE TABLE IF NOT EXISTS routing_settings(key TEXT PRIMARY KEY,value TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS model_card_inventory(model_key TEXT PRIMARY KEY,card TEXT NOT NULL,family_base TEXT NOT NULL,source TEXT NOT NULL,updated_at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS model_classifications(model TEXT PRIMARY KEY,family TEXT,successor_of TEXT,at INTEGER NOT NULL);
         CREATE TABLE IF NOT EXISTS model_version_bumps(id INTEGER PRIMARY KEY AUTOINCREMENT,from_model TEXT NOT NULL,to_model TEXT NOT NULL,deployments_updated INTEGER NOT NULL,at INTEGER NOT NULL);",
    )?;
    load_card_inventory(database);
    refresh_inherited_model_cards(database)
}

pub(crate) fn refresh_inherited_model_cards(database: &Database) -> Result<(), String> {
    let connection = database.connect()?;
    let mut statement = connection.prepare(
        "SELECT model_key,card,family_base FROM model_card_inventory WHERE source='llm-inherit'",
    )?;
    let mut stale = Vec::new();
    while statement.step()? == SQLITE_ROW {
        let key = statement.text(0);
        let stored = statement.text(1);
        let family = statement.text(2);
        let refreshed = inherit_card(&family).encode();
        if stored != refreshed {
            stale.push((key, family, refreshed));
        }
    }
    drop(statement);
    drop(connection);
    for (key, family, card) in stale {
        database.upsert_model_card(&key, &card, &family, "llm-inherit")?;
    }
    Ok(())
}

pub(crate) fn auto_bump_enabled(database: &Database) -> bool {
    database
        .get_setting(SETTING_AUTO_BUMP)
        .ok()
        .flatten()
        .map(|value| value != "false")
        .unwrap_or(true)
}

pub(crate) fn model_intelligence_admin_run(state: &Arc<AppState>) -> HttpResponse {
    let mut pass = pass_state().lock().expect("pass state lock");
    if pass.running {
        return HttpResponse::json(202, object([("status", Json::string("already_running"))]));
    }
    pass.running = true;
    drop(pass);
    let worker = state.clone();
    thread::spawn(move || {
        let started = Instant::now();
        let summary = run_model_intelligence_pass(&worker, true);
        let mut pass = pass_state().lock().expect("pass state lock");
        pass.running = false;
        pass.last_pass_at = unix_seconds();
        pass.last_duration_ms = started.elapsed().as_millis() as u64;
        pass.last_summary = Some(summary);
    });
    HttpResponse::json(202, object([("status", Json::string("started"))]))
}

pub(crate) fn model_intelligence_admin_status(state: &Arc<AppState>) -> HttpResponse {
    let pass = pass_state().lock().expect("pass state lock");
    HttpResponse::json(
        200,
        object([
            ("running", Json::Bool(pass.running)),
            ("last_pass_at", Json::number(pass.last_pass_at)),
            ("last_duration_ms", Json::number(pass.last_duration_ms)),
            (
                "last_summary",
                pass.last_summary.clone().unwrap_or(Json::Null),
            ),
            (
                "auto_version_bump",
                Json::Bool(auto_bump_enabled(&state.db)),
            ),
            (
                "pending_models",
                Json::number(pending_models(state).len() as u64),
            ),
            (
                "recent_bumps",
                state.db.list_version_bumps().unwrap_or(Json::Null),
            ),
        ]),
    )
}

pub(crate) fn admin_routing_with_settings(state: &AppState) -> HttpResponse {
    let registry = state.routing.read().expect("routing lock");
    let mut value = routing_registry_response(&registry);
    let compatibility_profiles = public_profile_report(&registry);
    drop(registry);
    if let Json::Object(fields) = &mut value {
        fields.insert(
            SETTING_AUTO_BUMP.to_string(),
            Json::Bool(auto_bump_enabled(&state.db)),
        );
        fields.insert("compatibility_profiles".to_string(), compatibility_profiles);
    }
    HttpResponse::json(200, value)
}

impl Database {
    fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare("SELECT value FROM routing_settings WHERE key=?")?;
        statement.bind_text(1, key)?;
        Ok((statement.step()? == SQLITE_ROW).then(|| statement.text(0)))
    }

    pub(crate) fn upsert_model_card(
        &self,
        key: &str,
        card: &str,
        family: &str,
        source: &str,
    ) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO model_card_inventory(model_key,card,family_base,source,updated_at) VALUES(?,?,?,?,?) ON CONFLICT(model_key) DO UPDATE SET card=excluded.card,family_base=excluded.family_base,source=excluded.source,updated_at=excluded.updated_at",
        )?;
        statement.bind_text(1, key)?;
        statement.bind_text(2, card)?;
        statement.bind_text(3, family)?;
        statement.bind_text(4, source)?;
        statement.bind_i64(5, unix_seconds() as i64)?;
        statement.done()
    }

    pub(crate) fn load_model_card_rows(&self) -> Result<Vec<(String, String)>, String> {
        let connection = self.connect()?;
        let mut statement =
            connection.prepare("SELECT model_key,card FROM model_card_inventory")?;
        let mut rows = Vec::new();
        while statement.step()? == SQLITE_ROW {
            rows.push((statement.text(0), statement.text(1)));
        }
        Ok(rows)
    }

    pub(crate) fn record_classification(
        &self,
        model: &str,
        family: Option<&str>,
        successor_of: Option<&str>,
    ) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO model_classifications(model,family,successor_of,at) VALUES(?,?,?,?) ON CONFLICT(model) DO UPDATE SET family=excluded.family,successor_of=excluded.successor_of,at=excluded.at",
        )?;
        statement.bind_text(1, model)?;
        statement.bind_text(2, family.unwrap_or_default())?;
        statement.bind_text(3, successor_of.unwrap_or_default())?;
        statement.bind_i64(4, unix_seconds() as i64)?;
        statement.done()
    }

    pub(crate) fn classified_models(&self) -> Result<std::collections::HashSet<String>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare("SELECT model FROM model_classifications")?;
        let mut rows = std::collections::HashSet::new();
        while statement.step()? == SQLITE_ROW {
            rows.insert(statement.text(0));
        }
        Ok(rows)
    }

    /// Every recorded successor edge, oldest first, so adoption retries until
    /// each provider lists the new version.
    pub(crate) fn successor_edges(&self) -> Result<Vec<(String, String)>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT successor_of,model FROM model_classifications WHERE successor_of<>'' ORDER BY at",
        )?;
        let mut rows = Vec::new();
        while statement.step()? == SQLITE_ROW {
            rows.push((statement.text(0), statement.text(1)));
        }
        Ok(rows)
    }

    pub(crate) fn record_version_bump(
        &self,
        from: &str,
        to: &str,
        count: u64,
    ) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO model_version_bumps(from_model,to_model,deployments_updated,at) VALUES(?,?,?,?)",
        )?;
        statement.bind_text(1, from)?;
        statement.bind_text(2, to)?;
        statement.bind_i64(3, count as i64)?;
        statement.bind_i64(4, unix_seconds() as i64)?;
        statement.done()
    }

    pub(crate) fn list_version_bumps(&self) -> Result<Json, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT from_model,to_model,deployments_updated,at FROM model_version_bumps ORDER BY id DESC LIMIT 50",
        )?;
        let mut rows = Vec::new();
        while statement.step()? == SQLITE_ROW {
            rows.push(object([
                ("from", Json::string(statement.text(0))),
                ("to", Json::string(statement.text(1))),
                (
                    "deployments",
                    Json::number(statement.integer(2).max(0) as u64),
                ),
                ("at", Json::number(statement.integer(3).max(0) as u64)),
            ]));
        }
        Ok(Json::Array(rows))
    }
}
