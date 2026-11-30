use super::*;

mod activity;
mod queries;

use activity::*;

struct UserView {
    id: String,
    name: String,
    plan: String,
    group_id: Option<String>,
    created_at: u64,
    mapped: bool,
    tokens: Vec<Json>,
    activity: Activity,
}

pub(super) fn report(
    state: &AppState,
    range_key: &str,
    from: Option<u64>,
    to_exclusive: u64,
) -> Result<Json, String> {
    let connection = state.db.connect()?;
    connection.exec("BEGIN")?;
    let snapshot = (|| {
        Ok((
            queries::load_users(&connection)?,
            queries::load_user_names(&connection)?,
            queries::load_tokens(&connection, true)?,
            queries::load_tokens(&connection, false)?,
            queries::load_activity(&connection, from, to_exclusive)?,
            queries::recent_circuit_events(&connection, from, to_exclusive)?,
        ))
    })();
    let (user_rows, names, token_snapshot, token_archive, mut activity, recent) = match snapshot {
        Ok(snapshot) => {
            connection.exec("COMMIT")?;
            snapshot
        }
        Err(error) => {
            let _ = connection.exec("ROLLBACK");
            return Err(error);
        }
    };
    *state.tokens.write().expect("tokens lock") = token_snapshot.clone();
    let metadata = token_archive
        .iter()
        .map(|(hash, quota)| (hash.clone(), (quota.user_id.clone(), quota.label.clone())))
        .collect::<HashMap<_, _>>();
    let mut users = user_rows
        .into_iter()
        .map(|user| {
            (
                user.id.clone(),
                UserView {
                    id: user.id,
                    name: user.name,
                    plan: user.plan,
                    group_id: user.group_id,
                    created_at: user.created_at,
                    mapped: true,
                    tokens: Vec::new(),
                    activity: Activity::default(),
                },
            )
        })
        .collect::<HashMap<_, _>>();

    let mut active_tokens = 0_u64;
    for (hash, quota) in &token_snapshot {
        let token_activity = activity.remove(hash).unwrap_or_default();
        if token_activity.recorded_requests > 0 || token_activity.circuit_open_events > 0 {
            active_tokens += 1;
        }
        let user = users
            .entry(quota.user_id.clone())
            .or_insert_with(|| UserView {
                id: quota.user_id.clone(),
                name: quota.user_id.clone(),
                plan: "unmapped".to_string(),
                group_id: None,
                created_at: 0,
                mapped: false,
                tokens: Vec::new(),
                activity: Activity::default(),
            });
        user.activity.merge(&token_activity);
        user.tokens.push(token_json(hash, quota, &token_activity));
    }

    let unattributed = activity.remove("").unwrap_or_default();
    let mut retired = activity
        .into_iter()
        .map(|(hash, usage)| {
            let (user_id, label) = metadata
                .get(&hash)
                .cloned()
                .unwrap_or_else(|| ("retired".to_string(), "Retired/unknown token".to_string()));
            object([
                ("fingerprint", Json::string(fingerprint(&hash))),
                ("user_id", Json::string(&user_id)),
                (
                    "user_name",
                    Json::string(names.get(&user_id).unwrap_or(&user_id)),
                ),
                ("token_label", Json::string(label)),
                ("usage", usage.to_json()),
            ])
        })
        .collect::<Vec<_>>();
    retired.sort_by_key(|row| {
        std::cmp::Reverse(
            row.get("usage")
                .and_then(|usage| usage.get("recorded_requests"))
                .and_then(Json::as_u64)
                .unwrap_or(0),
        )
    });
    let retired_requests = retired
        .iter()
        .filter_map(|row| row.get("usage"))
        .filter_map(|usage| usage.get("recorded_requests"))
        .filter_map(Json::as_u64)
        .sum::<u64>();

    let mut data = users
        .into_values()
        .map(|mut user| {
            user.tokens.sort_by_key(|token| {
                std::cmp::Reverse(
                    token
                        .get("usage")
                        .and_then(|usage| usage.get("recorded_requests"))
                        .and_then(Json::as_u64)
                        .unwrap_or(0),
                )
            });
            object([
                ("id", Json::string(user.id)),
                ("name", Json::string(user.name)),
                ("plan", Json::string(user.plan)),
                (
                    "group_id",
                    user.group_id.map(Json::string).unwrap_or(Json::Null),
                ),
                ("created_at", Json::number(user.created_at)),
                ("mapped", Json::Bool(user.mapped)),
                ("usage", user.activity.to_json()),
                ("tokens", Json::Array(user.tokens)),
            ])
        })
        .collect::<Vec<_>>();
    data.sort_by_key(|user| {
        std::cmp::Reverse(
            user.get("usage")
                .and_then(|usage| usage.get("recorded_requests"))
                .and_then(Json::as_u64)
                .unwrap_or(0),
        )
    });

    let recent = recent
        .into_iter()
        .map(|event| {
            let (user_id, token_label) =
                metadata.get(&event.token_hash).cloned().unwrap_or_else(|| {
                    if event.token_hash.is_empty() {
                        ("unattributed".to_string(), "Admin/anonymous".to_string())
                    } else {
                        ("retired".to_string(), "Retired/unknown token".to_string())
                    }
                });
            object([
                ("at", Json::number(event.at)),
                ("request_id", Json::string(event.request_id)),
                ("user_id", Json::string(&user_id)),
                (
                    "user_name",
                    Json::string(names.get(&user_id).unwrap_or(&user_id)),
                ),
                ("token_label", Json::string(token_label)),
                (
                    "token_fingerprint",
                    Json::string(fingerprint(&event.token_hash)),
                ),
                ("provider_id", Json::string(event.provider_id)),
                ("deployment_id", Json::string(event.deployment_id)),
                ("requested_model", Json::string(event.requested_model)),
                ("upstream_model", Json::string(event.upstream_model)),
                ("attempt", Json::number(event.attempt)),
                ("failover_depth", Json::number(event.failover_depth)),
                ("status", Json::number(event.status)),
                ("transport_code", Json::number(event.transport_code)),
                ("reason", Json::string(event.reason)),
                ("opened_until", Json::number(event.opened_until)),
                (
                    "quarantine_seconds",
                    Json::number(event.opened_until.saturating_sub(event.at)),
                ),
            ])
        })
        .collect::<Vec<_>>();
    let mapped_requests = data
        .iter()
        .filter_map(|user| user.get("usage"))
        .filter_map(|usage| usage.get("recorded_requests"))
        .filter_map(Json::as_u64)
        .sum::<u64>();
    let recorded_requests = mapped_requests
        .saturating_add(unattributed.recorded_requests)
        .saturating_add(retired_requests);
    Ok(object([
        (
            "range",
            object([
                ("key", Json::string(range_key)),
                ("from", from.map(Json::number).unwrap_or(Json::Null)),
                ("to_exclusive", Json::number(to_exclusive)),
            ]),
        ),
        (
            "summary",
            object([
                ("users", Json::number(data.len())),
                ("tokens", Json::number(token_snapshot.len())),
                ("active_tokens", Json::number(active_tokens)),
                ("recorded_requests", Json::number(recorded_requests)),
                (
                    "unattributed_requests",
                    Json::number(unattributed.recorded_requests),
                ),
                (
                    "retired_or_unknown_requests",
                    Json::number(retired_requests),
                ),
            ]),
        ),
        ("data", Json::Array(data)),
        ("unattributed", unattributed.to_json()),
        ("retired_or_unknown_tokens", Json::Array(retired)),
        ("recent_circuit_opens", Json::Array(recent)),
        (
            "coverage",
            object([
                ("terminal_requests", Json::string("best_effort")),
                ("circuit_opens", Json::string("since_feature_deploy")),
                (
                    "unattributed",
                    Json::string("admin_session_admin_token_or_anonymous"),
                ),
            ]),
        ),
    ]))
}
