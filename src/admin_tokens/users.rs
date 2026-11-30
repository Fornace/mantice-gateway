use super::*;

#[derive(Clone)]
struct UserPatch {
    name: String,
    plan: String,
    group_id: Option<String>,
}

fn parse_user_patch(
    state: &AppState,
    body: &[u8],
    current: (String, String, Option<String>),
) -> Result<UserPatch, HttpResponse> {
    let value = Json::parse(body).map_err(|error| private_error(400, error))?;
    let fields = match &value {
        Json::Object(fields) if !fields.is_empty() => fields,
        Json::Object(_) => return Err(private_error(400, "at least one user field is required")),
        _ => return Err(private_error(400, "user patch must be an object")),
    };
    if let Some(field) = fields
        .keys()
        .find(|field| !matches!(field.as_str(), "name" | "plan" | "group_id"))
    {
        return Err(private_error(400, format!("unknown user field {field}")));
    }
    let name = match fields.get("name") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| private_error(400, "name must be a string"))?
            .trim()
            .to_string(),
        None => current.0,
    };
    if name.is_empty() || name.chars().count() > 100 {
        return Err(private_error(400, "name must be 1 to 100 characters"));
    }
    let plan = match fields.get("plan") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| private_error(400, "plan must be a string"))?
            .to_string(),
        None => current.1,
    };
    if !valid_identifier(&plan) {
        return Err(private_error(400, "invalid plan"));
    }
    let group_id = match fields.get("group_id") {
        None => current.2,
        Some(Json::Null) => None,
        Some(group) => match group.as_str() {
            Some("") => None,
            Some(id) if valid_identifier(id) => Some(id.to_string()),
            _ => return Err(private_error(400, "invalid group_id")),
        },
    };
    if let Some(id) = group_id.as_deref() {
        match state.db.group_exists(id) {
            Ok(true) => {}
            Ok(false) => return Err(private_error(400, format!("group {id} does not exist"))),
            Err(error) => return Err(private_error(500, error)),
        }
    }
    Ok(UserPatch {
        name,
        plan,
        group_id,
    })
}

pub(crate) fn admin_update_user(state: &AppState, id: &str, body: &[u8]) -> HttpResponse {
    if !valid_identifier(id) {
        return private_error(400, "invalid user id");
    }
    let current = match state.db.get_user_fields(id) {
        Ok(Some(current)) => current,
        Ok(None) => return private_error(404, format!("user {id} not found")),
        Err(error) => return private_error(500, error),
    };
    let patch = match parse_user_patch(state, body, current) {
        Ok(patch) => patch,
        Err(response) => return response,
    };
    match state
        .db
        .update_user(id, &patch.name, &patch.plan, patch.group_id.as_deref())
    {
        Ok(true) => private_json(
            200,
            object([
                ("id", Json::string(id)),
                ("name", Json::string(patch.name)),
                ("plan", Json::string(patch.plan)),
                (
                    "group_id",
                    patch.group_id.map(Json::string).unwrap_or(Json::Null),
                ),
            ]),
        ),
        Ok(false) => private_error(404, format!("user {id} not found")),
        Err(error) => private_error(500, error),
    }
}

pub(crate) fn admin_delete_user(state: &AppState, id: &str) -> HttpResponse {
    if !valid_identifier(id) {
        return private_error(400, "invalid user id");
    }
    match state.db.active_user_exists(id) {
        Ok(false) => return private_error(404, format!("user {id} not found")),
        Err(error) => return private_error(500, error),
        Ok(true) => {}
    }
    match state.db.delete_user(id) {
        Ok(hashes) => {
            let mut tokens = state.tokens.write().expect("tokens lock");
            for hash in &hashes {
                tokens.remove(hash);
            }
            private_json(
                200,
                object([
                    ("deleted", Json::Bool(true)),
                    ("id", Json::string(id)),
                    ("tokens_deleted", Json::number(hashes.len() as u64)),
                ]),
            )
        }
        Err(error) => private_error(500, error),
    }
}
