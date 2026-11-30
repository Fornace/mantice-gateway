//! Per-key rows for the same snapshot and window as the usage headline.

use crate::*;

pub(super) fn usage_token_rows(
    connection: &DbConnection,
    stats: BTreeMap<String, DeploymentRangeStats>,
) -> Result<Json, String> {
    let mut metadata = BTreeMap::new();
    let mut statement = connection.prepare(
        "SELECT token_hash,user_id,label,request_limit,token_limit,requests_used,tokens_used,\
         window_start,window_seconds,max_budget_usd,spend_usd,budget_window_seconds,\
         budget_reset_at,expires_at,enabled,deleted_at FROM tokens",
    )?;
    while statement.step()? == SQLITE_ROW {
        let hash = statement.text(0);
        if statement.integer(15) != 0 && !stats.contains_key(&hash) {
            continue;
        }
        metadata.insert(
            hash,
            object([
                ("user_id", Json::string(statement.text(1))),
                ("label", Json::string(statement.text(2))),
                ("request_limit", Json::number(statement.integer(3).max(0))),
                ("token_limit", Json::number(statement.integer(4).max(0))),
                ("requests_used", Json::number(statement.integer(5).max(0))),
                ("tokens_used", Json::number(statement.integer(6).max(0))),
                ("window_start", Json::number(statement.integer(7).max(0))),
                ("window_seconds", Json::number(statement.integer(8).max(0))),
                ("max_budget_usd", Json::number(statement.double(9).max(0.0))),
                ("spend_usd", Json::number(statement.double(10).max(0.0))),
                (
                    "budget_window_seconds",
                    Json::number(statement.integer(11).max(0)),
                ),
                (
                    "budget_reset_at",
                    Json::number(statement.integer(12).max(0)),
                ),
                ("expires_at", Json::number(statement.integer(13).max(0))),
                ("enabled", Json::Bool(statement.integer(14) != 0)),
                ("deleted", Json::Bool(statement.integer(15) != 0)),
            ]),
        );
    }
    let mut rows = Vec::new();
    for (hash, stat) in stats {
        let token = metadata.remove(&hash);
        let kind = if hash.is_empty() {
            "unattributed"
        } else if token.is_some() {
            "key"
        } else {
            "unknown"
        };
        rows.push(object([
            (
                "fingerprint",
                Json::string(hash.chars().take(12).collect::<String>()),
            ),
            ("kind", Json::string(kind)),
            ("token", token.unwrap_or(Json::Null)),
            ("usage", token_usage(&stat)),
        ]));
    }
    for (hash, token) in metadata {
        if token.get("deleted").and_then(Json::as_bool) == Some(true) {
            continue;
        }
        rows.push(object([
            (
                "fingerprint",
                Json::string(hash.chars().take(12).collect::<String>()),
            ),
            ("kind", Json::string("key")),
            ("token", token),
            ("usage", token_usage(&DeploymentRangeStats::default())),
        ]));
    }
    Ok(Json::Array(rows))
}

fn token_usage(stat: &DeploymentRangeStats) -> Json {
    object([
        ("requests", Json::number(stat.requests)),
        ("input_tokens", Json::number(stat.input_tokens)),
        (
            "cached_input_tokens",
            Json::number(stat.cached_input_tokens),
        ),
        ("output_tokens", Json::number(stat.output_tokens)),
        ("cost_usd", Json::number(round_usd(stat.cost_usd))),
    ])
}
