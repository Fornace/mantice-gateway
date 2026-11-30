use crate::*;

impl Database {
    pub(crate) fn load_routing(&self) -> Result<RoutingRegistry, String> {
        let connection = self.connect()?;
        connection.exec("BEGIN")?;
        let result = (|| {
            let mut registry = RoutingRegistry::default();
            let mut providers =
                connection.prepare("SELECT json FROM routing_provider_accounts ORDER BY id")?;
            while providers.step()? == SQLITE_ROW {
                registry.providers.push(provider_from_json(&Json::parse(
                    providers.text(0).as_bytes(),
                )?)?);
            }
            let mut deployments =
                connection.prepare("SELECT json FROM routing_deployments ORDER BY id")?;
            while deployments.step()? == SQLITE_ROW {
                registry.deployments.push(deployment_from_json(&Json::parse(
                    deployments.text(0).as_bytes(),
                )?)?);
            }
            let mut groups =
                connection.prepare("SELECT json FROM routing_model_groups ORDER BY name")?;
            while groups.step()? == SQLITE_ROW {
                registry
                    .model_groups
                    .push(model_group_from_json(&Json::parse(
                        groups.text(0).as_bytes(),
                    )?)?);
            }
            let mut aliases =
                connection.prepare("SELECT alias,target FROM routing_aliases ORDER BY alias")?;
            while aliases.step()? == SQLITE_ROW {
                registry.aliases.insert(aliases.text(0), aliases.text(1));
            }
            let mut fallbacks = connection
                .prepare("SELECT source,target FROM routing_fallbacks ORDER BY source,position")?;
            while fallbacks.step()? == SQLITE_ROW {
                registry
                    .fallbacks
                    .entry(fallbacks.text(0))
                    .or_default()
                    .push(fallbacks.text(1));
            }
            Ok(registry)
        })();
        match result {
            Ok(registry) => {
                connection.exec("COMMIT")?;
                Ok(registry)
            }
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
    pub fn replace_routing(&self, registry: &RoutingRegistry) -> Result<(), String> {
        self.replace_routing_and_setting(registry, None)
    }

    pub(crate) fn replace_routing_and_setting(
        &self,
        registry: &RoutingRegistry,
        auto_version_bump: Option<bool>,
    ) -> Result<(), String> {
        validate_routing_registry(registry)?;
        let connection = self.connect()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            connection.exec(
                "DELETE FROM routing_provider_accounts;
                 DELETE FROM routing_deployments;
                 DELETE FROM routing_model_groups;
                 DELETE FROM routing_aliases;
                 DELETE FROM routing_fallbacks;",
            )?;
            for provider in &registry.providers {
                let mut statement = connection
                    .prepare("INSERT INTO routing_provider_accounts(id,json) VALUES(?,?)")?;
                statement.bind_text(1, &provider.id)?;
                statement.bind_text(2, &provider_to_json(provider).encode())?;
                statement.done()?;
            }
            for deployment in &registry.deployments {
                let mut statement =
                    connection.prepare("INSERT INTO routing_deployments(id,json) VALUES(?,?)")?;
                statement.bind_text(1, &deployment.id)?;
                statement.bind_text(2, &deployment_to_json(deployment).encode())?;
                statement.done()?;
            }
            for group in &registry.model_groups {
                let mut statement = connection
                    .prepare("INSERT INTO routing_model_groups(name,json) VALUES(?,?)")?;
                statement.bind_text(1, &group.name)?;
                statement.bind_text(2, &model_group_to_json(group).encode())?;
                statement.done()?;
            }
            for (alias, target) in &registry.aliases {
                let mut statement =
                    connection.prepare("INSERT INTO routing_aliases(alias,target) VALUES(?,?)")?;
                statement.bind_text(1, alias)?;
                statement.bind_text(2, target)?;
                statement.done()?;
            }
            for (source, targets) in &registry.fallbacks {
                for (position, target) in targets.iter().enumerate() {
                    let mut statement = connection.prepare(
                        "INSERT INTO routing_fallbacks(source,position,target) VALUES(?,?,?)",
                    )?;
                    statement.bind_text(1, source)?;
                    statement.bind_i64(2, position as i64)?;
                    statement.bind_text(3, target)?;
                    statement.done()?;
                }
            }
            if let Some(enabled) = auto_version_bump {
                let mut statement = connection.prepare(
                    "INSERT INTO routing_settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                )?;
                statement.bind_text(1, SETTING_AUTO_BUMP)?;
                statement.bind_text(2, if enabled { "true" } else { "false" })?;
                statement.done()?;
            }
            Ok(())
        })();
        match result {
            Ok(()) => connection.exec("COMMIT"),
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
    pub(crate) fn replace_discovery(
        &self,
        provider_id: &str,
        models: &[DiscoveredModel],
    ) -> Result<(), String> {
        let connection = self.connect()?;
        connection.exec("BEGIN IMMEDIATE")?;
        let result = (|| {
            let mut delete = connection
                .prepare("DELETE FROM routing_discovery_inventory WHERE provider_id=?")?;
            delete.bind_text(1, provider_id)?;
            delete.done()?;
            let mut delete_capabilities = connection
                .prepare("DELETE FROM provider_model_capabilities WHERE provider_id=?")?;
            delete_capabilities.bind_text(1, provider_id)?;
            delete_capabilities.done()?;
            for model in models {
                let mut insert = connection.prepare(
                    "INSERT INTO routing_discovery_inventory(provider_id,model_id,discovered_at) VALUES(?,?,?)",
                )?;
                insert.bind_text(1, provider_id)?;
                insert.bind_text(2, &model.id)?;
                insert.bind_i64(3, unix_seconds() as i64)?;
                insert.done()?;
                if let Some(reasoning) = &model.reasoning {
                    let mut insert = connection.prepare(
                        "INSERT INTO provider_model_capabilities(provider_id,model_id,reasoning) VALUES(?,?,?)",
                    )?;
                    insert.bind_text(1, provider_id)?;
                    insert.bind_text(2, &model.id)?;
                    insert.bind_text(3, &reasoning.encode())?;
                    insert.done()?;
                }
            }
            Ok(())
        })();
        match result {
            Ok(()) => connection.exec("COMMIT"),
            Err(error) => {
                let _ = connection.exec("ROLLBACK");
                Err(error)
            }
        }
    }
    pub(crate) fn load_discovery(&self, provider_id: Option<&str>) -> Result<Vec<Json>, String> {
        let connection = self.connect()?;
        let sql = if provider_id.is_some() {
            "SELECT provider_id,model_id,discovered_at FROM routing_discovery_inventory WHERE provider_id=? ORDER BY model_id"
        } else {
            "SELECT provider_id,model_id,discovered_at FROM routing_discovery_inventory ORDER BY provider_id,model_id"
        };
        let mut statement = connection.prepare(sql)?;
        if let Some(provider_id) = provider_id {
            statement.bind_text(1, provider_id)?;
        }
        let mut rows = Vec::new();
        while statement.step()? == SQLITE_ROW {
            rows.push(object([
                ("provider_id", Json::string(statement.text(0))),
                ("model_id", Json::string(statement.text(1))),
                ("discovered_at", Json::number(statement.integer(2).max(0))),
            ]));
        }
        Ok(rows)
    }
    pub(crate) fn get_app_setting(&self, key: &str) -> Result<Option<String>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare("SELECT value FROM routing_settings WHERE key=?")?;
        statement.bind_text(1, key)?;
        if statement.step()? == SQLITE_ROW {
            Ok(Some(statement.text(0)))
        } else {
            Ok(None)
        }
    }
    pub(crate) fn set_app_setting(&self, key: &str, value: &str) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO routing_settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
        )?;
        statement.bind_text(1, key)?;
        statement.bind_text(2, value)?;
        statement.done()
    }
}
