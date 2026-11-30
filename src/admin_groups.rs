use super::*;
use admin_tokens::{private_error, private_json, valid_identifier};

mod contract;
use contract::*;

pub(super) fn admin_list_groups(state: &AppState) -> HttpResponse {
    let groups = match state.db.list_groups() {
        Ok(groups) => groups,
        Err(error) => return private_error(500, error),
    };
    let mut data = Vec::new();
    for g in groups {
        data.push(group_json(&g));
    }
    private_json(200, object([("data", Json::Array(data))]))
}

pub(super) fn admin_create_group(state: &AppState, body: &[u8]) -> HttpResponse {
    let value = match Json::parse(body) {
        Ok(value) => value,
        Err(error) => return private_error(400, error),
    };
    if let Err(error) = validate_fields(&value, true) {
        return private_error(400, error);
    }
    let id = match value.get("id").and_then(Json::as_str) {
        Some(val) if valid_identifier(val) => val.to_string(),
        Some(_) => return private_error(400, "invalid group id"),
        None => match secure_random::secret() {
            Ok(secret) => format!("grp_{}", &secret[..16]),
            Err(error) => return private_error(503, error),
        },
    };
    let name = value
        .get("name")
        .and_then(Json::as_str)
        .unwrap_or("")
        .trim();
    if name.is_empty() || name.chars().count() > 100 {
        return private_error(400, "group name must be 1 to 100 characters");
    }
    let description = match description(&value, "") {
        Ok(description) => description,
        Err(error) => return private_error(400, error),
    };
    let allowed_models = match model_list(value.get("allowed_models")) {
        Ok(m) => m,
        Err(e) => return private_error(400, e),
    };
    let max_budget_usd = match json_nonnegative_f64(&value, &["max_budget_usd"], 0.0) {
        Ok(b) => b,
        Err(e) => return private_error(400, e),
    };
    let budget_window_seconds = match u64_field(&value, "budget_window_seconds", 2_592_000) {
        Ok(window) => window,
        Err(error) => return private_error(400, error),
    };
    let request_limit = match u64_field(&value, "request_limit", 0) {
        Ok(limit) => limit,
        Err(error) => return private_error(400, error),
    };

    let now = unix_seconds();
    let group = Group {
        id: id.clone(),
        name: name.to_string(),
        description,
        allowed_models,
        max_budget_usd,
        spend_usd: 0.0,
        budget_window_seconds,
        budget_reset_at: if budget_window_seconds > 0 {
            now.saturating_add(budget_window_seconds)
        } else {
            0
        },
        request_limit,
        requests_used: 0,
        created_at: now,
    };

    if let Err(error) = state.db.create_group(&group) {
        return if error.contains("UNIQUE constraint failed") {
            private_error(409, format!("group {id} already exists"))
        } else {
            private_error(500, error)
        };
    }

    private_json(201, group_json(&group))
}

pub(super) fn admin_get_group(state: &AppState, id: &str) -> HttpResponse {
    match state.db.get_group(id) {
        Ok(Some(group)) => private_json(200, group_json(&group)),
        Ok(None) => private_error(404, format!("group {id} not found")),
        Err(error) => private_error(500, error),
    }
}

pub(super) fn admin_update_group(state: &AppState, id: &str, body: &[u8]) -> HttpResponse {
    let mut group = match state.db.get_group(id) {
        Ok(Some(g)) => g,
        Ok(None) => return private_error(404, format!("group {id} not found")),
        Err(error) => return private_error(500, error),
    };
    let value = match Json::parse(body) {
        Ok(v) => v,
        Err(error) => return private_error(400, error),
    };
    if let Err(error) = validate_fields(&value, false) {
        return private_error(400, error);
    }
    if let Some(name) = value.get("name") {
        let Some(name) = name.as_str() else {
            return private_error(400, "group name must be a string");
        };
        if name.trim().is_empty() || name.chars().count() > 100 {
            return private_error(400, "group name must be 1 to 100 characters");
        }
        group.name = name.to_string();
    }
    if value.get("description").is_some() {
        group.description = match description(&value, &group.description) {
            Ok(description) => description,
            Err(error) => return private_error(400, error),
        };
    }
    if value.get("allowed_models").is_some() {
        group.allowed_models = match model_list(value.get("allowed_models")) {
            Ok(models) => models,
            Err(error) => return private_error(400, error),
        };
    }
    if value.get("max_budget_usd").is_some() {
        group.max_budget_usd =
            match json_nonnegative_f64(&value, &["max_budget_usd"], group.max_budget_usd) {
                Ok(budget) => budget,
                Err(error) => return private_error(400, error),
            };
    }
    let window = match u64_field(&value, "budget_window_seconds", group.budget_window_seconds) {
        Ok(window) => window,
        Err(error) => return private_error(400, error),
    };
    let reset_window = match bool_field(&value, "reset_window", false) {
        Ok(reset) => reset,
        Err(error) => return private_error(400, error),
    };
    if reset_window || window != group.budget_window_seconds {
        group.budget_window_seconds = window;
        group.spend_usd = 0.0;
        group.requests_used = 0;
        group.budget_reset_at = if window == 0 {
            0
        } else {
            unix_seconds().saturating_add(window)
        };
    }
    group.request_limit = match u64_field(&value, "request_limit", group.request_limit) {
        Ok(limit) => limit,
        Err(error) => return private_error(400, error),
    };

    if let Err(error) = state.db.update_group(&group) {
        return private_error(500, error);
    }
    private_json(200, group_json(&group))
}

pub(super) fn admin_delete_group(state: &AppState, id: &str) -> HttpResponse {
    match state.db.group_member_count(id) {
        Ok(count) if count > 0 => {
            return private_error(409, format!("group {id} still has {count} members"));
        }
        Ok(_) => {}
        Err(error) => return private_error(500, error),
    }
    match state.db.delete_group(id) {
        Ok(false) => return private_error(404, format!("group {id} not found")),
        Ok(true) => {}
        Err(error) => return private_error(500, error),
    }
    private_json(
        200,
        object([("deleted", Json::Bool(true)), ("id", Json::string(id))]),
    )
}

fn group_json(group: &Group) -> Json {
    object([
        ("id", Json::string(&group.id)),
        ("name", Json::string(&group.name)),
        ("description", Json::string(&group.description)),
        (
            "allowed_models",
            Json::Array(group.allowed_models.iter().map(Json::string).collect()),
        ),
        ("max_budget_usd", Json::number(group.max_budget_usd)),
        ("spend_usd", Json::number(group.spend_usd)),
        (
            "budget_window_seconds",
            Json::number(group.budget_window_seconds),
        ),
        ("budget_reset_at", Json::number(group.budget_reset_at)),
        ("request_limit", Json::number(group.request_limit)),
        ("requests_used", Json::number(group.requests_used)),
        ("created_at", Json::number(group.created_at)),
    ])
}

impl Database {
    pub(super) fn create_group(&self, group: &Group) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "INSERT INTO groups(id,name,description,allowed_models,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,request_limit,requests_used,created_at) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
        )?;
        statement.bind_text(1, &group.id)?;
        statement.bind_text(2, &group.name)?;
        statement.bind_text(3, &group.description)?;
        statement.bind_text(4, &allowed_models_json(&group.allowed_models))?;
        statement.bind_f64(5, group.max_budget_usd)?;
        statement.bind_f64(6, group.spend_usd)?;
        statement.bind_i64(7, group.budget_window_seconds as i64)?;
        statement.bind_i64(8, group.budget_reset_at as i64)?;
        statement.bind_i64(9, group.request_limit as i64)?;
        statement.bind_i64(10, group.requests_used as i64)?;
        statement.bind_i64(11, group.created_at as i64)?;
        statement.done()
    }

    pub(super) fn get_group(&self, id: &str) -> Result<Option<Group>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT id,name,description,allowed_models,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,request_limit,requests_used,created_at FROM groups WHERE id = ?",
        )?;
        statement.bind_text(1, id)?;
        if statement.step()? == SQLITE_ROW {
            Ok(Some(Group {
                id: statement.text(0),
                name: statement.text(1),
                description: statement.text(2),
                allowed_models: parse_allowed_models(&statement.text(3))?,
                max_budget_usd: statement.double(4).max(0.0),
                spend_usd: statement.double(5).max(0.0),
                budget_window_seconds: statement.integer(6).max(0) as u64,
                budget_reset_at: statement.integer(7).max(0) as u64,
                request_limit: statement.integer(8).max(0) as u64,
                requests_used: statement.integer(9).max(0) as u64,
                created_at: statement.integer(10).max(0) as u64,
            }))
        } else {
            Ok(None)
        }
    }

    pub(super) fn list_groups(&self) -> Result<Vec<Group>, String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT id,name,description,allowed_models,max_budget_usd,spend_usd,budget_window_seconds,budget_reset_at,request_limit,requests_used,created_at FROM groups ORDER BY name ASC",
        )?;
        let mut groups = Vec::new();
        while statement.step()? == SQLITE_ROW {
            groups.push(Group {
                id: statement.text(0),
                name: statement.text(1),
                description: statement.text(2),
                allowed_models: parse_allowed_models(&statement.text(3))?,
                max_budget_usd: statement.double(4).max(0.0),
                spend_usd: statement.double(5).max(0.0),
                budget_window_seconds: statement.integer(6).max(0) as u64,
                budget_reset_at: statement.integer(7).max(0) as u64,
                request_limit: statement.integer(8).max(0) as u64,
                requests_used: statement.integer(9).max(0) as u64,
                created_at: statement.integer(10).max(0) as u64,
            });
        }
        Ok(groups)
    }

    pub(super) fn update_group(&self, group: &Group) -> Result<(), String> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "UPDATE groups SET name=?, description=?, allowed_models=?, max_budget_usd=?, spend_usd=?, budget_window_seconds=?, budget_reset_at=?, request_limit=?, requests_used=? WHERE id=?",
        )?;
        statement.bind_text(1, &group.name)?;
        statement.bind_text(2, &group.description)?;
        statement.bind_text(3, &allowed_models_json(&group.allowed_models))?;
        statement.bind_f64(4, group.max_budget_usd)?;
        statement.bind_f64(5, group.spend_usd)?;
        statement.bind_i64(6, group.budget_window_seconds as i64)?;
        statement.bind_i64(7, group.budget_reset_at as i64)?;
        statement.bind_i64(8, group.request_limit as i64)?;
        statement.bind_i64(9, group.requests_used as i64)?;
        statement.bind_text(10, &group.id)?;
        statement.done()
    }

    pub(super) fn delete_group(&self, id: &str) -> Result<bool, String> {
        let connection = self.connect()?;
        let mut existing = connection.prepare("SELECT 1 FROM groups WHERE id = ?")?;
        existing.bind_text(1, id)?;
        if existing.step()? != SQLITE_ROW {
            return Ok(false);
        }
        let mut statement = connection.prepare("DELETE FROM groups WHERE id = ?")?;
        statement.bind_text(1, id)?;
        statement.done()?;
        Ok(true)
    }

    pub(super) fn group_member_count(&self, id: &str) -> Result<u64, String> {
        let connection = self.connect()?;
        let mut statement =
            connection.prepare("SELECT COUNT(*) FROM users WHERE group_id = ? AND deleted_at=0")?;
        statement.bind_text(1, id)?;
        statement.step()?;
        Ok(statement.integer(0).max(0) as u64)
    }

    pub(super) fn get_user_group_id(&self, user_id: &str) -> Result<Option<String>, String> {
        let connection = self.connect()?;
        let mut statement =
            connection.prepare("SELECT group_id FROM users WHERE id = ? AND deleted_at=0")?;
        statement.bind_text(1, user_id)?;
        if statement.step()? == SQLITE_ROW {
            let gid = statement.text(0);
            if gid.is_empty() {
                Ok(None)
            } else {
                Ok(Some(gid))
            }
        } else {
            Ok(None)
        }
    }
}
