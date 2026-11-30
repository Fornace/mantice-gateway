use super::*;
use crate::*;

pub(crate) fn run_pace(
    state: &Arc<AppState>,
    id: &str,
    model: &str,
    prompt: &str,
) -> Result<(), String> {
    update_run(&state.db, id, "executing", 0, &Json::Null, "")?;
    let body = object([
        ("model", Json::string(model)),
        (
            "messages",
            Json::Array(vec![object([
                ("role", Json::string("user")),
                ("content", Json::string(prompt)),
            ])]),
        ),
        ("max_tokens", Json::number(32)),
    ]);
    let (status, latency, response) = request(state, "/v1/chat/completions", body);
    let result = object([
        ("probe_type", Json::string("single_call_smoke")),
        ("decision_grade_pace", Json::Bool(false)),
        ("http_status", Json::number(status)),
        ("latency_ms", Json::number(latency)),
        ("success", Json::Bool((200..300).contains(&status))),
        ("response", response),
    ]);
    update_run(
        &state.db,
        id,
        if (200..300).contains(&status) {
            "succeeded"
        } else {
            "failed"
        },
        1,
        &result,
        if (200..300).contains(&status) {
            ""
        } else {
            "PACE request failed"
        },
    )
}

pub(crate) fn run_compatibility(
    state: &Arc<AppState>,
    id: &str,
    model: &str,
    apis: &[String],
) -> Result<(), String> {
    update_run(&state.db, id, "executing", 0, &Json::Null, "")?;
    let mut results = Vec::new();
    for (index, api) in apis.iter().enumerate() {
        let (path, body) = tiny_request(api, model);
        let (status, latency, response) = request(state, path, body);
        let detail = response
            .get("error")
            .and_then(|error| error.get("message"))
            .and_then(Json::as_str)
            .unwrap_or("");
        results.push(object([
            ("api", Json::string(api)),
            ("path", Json::string(path)),
            ("status", Json::string(status_class(status))),
            ("http_status", Json::number(status)),
            ("latency_ms", Json::number(latency)),
            ("detail", Json::string(detail)),
        ]));
        update_run(
            &state.db,
            id,
            "executing",
            index as u64 + 1,
            &object([("results", Json::Array(results.clone()))]),
            "",
        )?;
    }
    update_run(
        &state.db,
        id,
        "succeeded",
        apis.len() as u64,
        &object([("results", Json::Array(results))]),
        "",
    )
}
