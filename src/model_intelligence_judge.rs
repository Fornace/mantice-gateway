use crate::*;
/* The model-intelligence judge: one cheap routed call per batch of newly seen
model ids, deciding successor and card-family relationships as JSON. Group
selection is universal for fresh setups: exact fast/flash names first, then
any group whose name says cheap tier, then the first public chat group. */

/* Judge targets for card inheritance on setups whose own fleet is unknown to
the builtin families. */
pub(crate) const CARD_EXEMPLARS: [&str; 9] = [
    "glm-5.3",
    "glm-5.3-flash",
    "gpt-5.6-sol",
    "k3",
    "grok-4.6",
    "deepseek-v4",
    "qwen3.8-max",
    "gemini-3.1-pro",
    "claude-opus-5",
];

pub(crate) fn cheap_tier_name(value: &str) -> bool {
    let value = value.to_ascii_lowercase();
    ["flash", "fast", "lite", "mini", "small", "cheap"]
        .iter()
        .any(|marker| value.contains(marker))
}

pub(crate) fn flash_judge_groups(routing: &RoutingRegistry) -> Vec<String> {
    let chat_groups: Vec<&ModelGroup> = routing
        .model_groups
        .iter()
        .filter(|group| group.enabled && group.public && group.mode == "chat")
        .collect();
    let mut ordered = Vec::new();
    for preferred in plugin::active_plugin()
        .preferred_judge_routes()
        .into_iter()
        .chain(["flash", "fast", "mini", "lite", "small"])
    {
        if chat_groups.iter().any(|group| group.name == preferred) {
            ordered.push(preferred.to_string());
        }
    }
    for group in &chat_groups {
        let has_cheap_model = routing.deployments.iter().any(|deployment| {
            deployment.enabled
                && deployment.model_group == group.name
                && cheap_tier_name(&deployment.upstream_model)
        });
        if (cheap_tier_name(&group.name) || has_cheap_model) && !ordered.contains(&group.name) {
            ordered.push(group.name.clone());
        }
    }
    ordered.truncate(3);
    ordered
}

pub(crate) fn judge_groups(routing: &RoutingRegistry) -> Vec<String> {
    let chat_groups: Vec<&ModelGroup> = routing
        .model_groups
        .iter()
        .filter(|group| group.enabled && group.public && group.mode == "chat")
        .collect();
    let mut ordered = flash_judge_groups(routing);
    for group in &chat_groups {
        if !ordered.contains(&group.name) {
            ordered.push(group.name.clone());
        }
    }
    ordered.truncate(3);
    ordered
}

pub(crate) fn judge_prompt(known: &[String], batch: &[String]) -> String {
    format!(
        "You maintain an LLM routing gateway and must relate newly offered model ids to known ones.\n\nKnown deployed models: {}\nWell-known model families you may reference for capability inheritance: {}\nNewly seen models: {}\n\nFor each newly seen model decide:\n- \"successor_of\": the known deployed model it directly replaces: same product line, SAME variant or tier, strictly newer version. Variant markers such as -flash, -fast, -air, -turbo, -mini, -lite, -pro, -max, -preview are different variants, not newer versions: glm-5.3-flash does NOT succeed glm-5.3. Use \"none\" when it is not a replacement.\n- \"card_family\": the model (deployed or well-known) whose capability card it should inherit, because it belongs to the closest family. Use \"none\" when nothing fits.\n\nIgnore letter case and path prefixes: ZHIPU/GLM-5.4 equals glm-5.4. When unsure, answer \"none\".\n\nReply with ONLY a JSON array, one object per newly seen model:\n[{{\"new\":\"<id>\",\"successor_of\":\"<known id or none>\",\"card_family\":\"<id or none>\"}}]",
        known.join(", "),
        CARD_EXEMPLARS.join(", "),
        batch.join(", "),
    )
}

pub(crate) fn extract_json_array(content: &str) -> Option<Json> {
    let trimmed = content.trim().trim_matches('`');
    let trimmed = trimmed.strip_prefix("json").unwrap_or(trimmed);
    let start = trimmed.find('[')?;
    let end = trimmed.rfind(']')?;
    Json::parse(&trimmed.as_bytes()[start..=end]).ok()
}

/* Normalize one judge reply into validated classifications: every "new" must
come from the batch, and successor/family answers must resolve against the
known deployed set or the builtin exemplars. */
pub(crate) fn parse_classifications(
    content: &str,
    batch: &[String],
    known: &[String],
) -> Result<Vec<Classification>, String> {
    let parsed = extract_json_array(content).ok_or_else(|| {
        format!(
            "judge reply was not a JSON array: {:?}",
            content.chars().take(120).collect::<String>()
        )
    })?;
    let rows: Vec<Json> = parsed
        .as_array()
        .map(|rows| rows.to_vec())
        .unwrap_or_default();
    let known_keys: Vec<String> = known
        .iter()
        .map(|model| model_basename(model))
        .chain(CARD_EXEMPLARS.iter().map(|model| model_basename(model)))
        .collect();
    let mut classifications = Vec::new();
    for row in rows {
        let new_model = model_basename(row.get("new").and_then(Json::as_str).unwrap_or_default());
        if new_model.is_empty() || !batch.contains(&new_model) {
            continue;
        }
        let resolve = |key: &str| {
            let value = model_basename(row.get(key).and_then(Json::as_str).unwrap_or_default());
            match value.is_empty() || value == "none" {
                true => None,
                false => known_keys.contains(&value).then_some(value),
            }
        };
        classifications.push(Classification {
            successor_of: resolve("successor_of"),
            card_family: resolve("card_family"),
            new_model,
        });
    }
    Ok(classifications)
}

pub(crate) fn ask_judge(state: &Arc<AppState>, prompt: &str) -> Result<String, String> {
    let groups = judge_groups(&state.routing.read().expect("routing lock"));
    for group in groups {
        let body = object([
            ("model", Json::string(&group)),
            (
                "messages",
                Json::Array(vec![object([
                    ("role", Json::string("user")),
                    ("content", Json::string(prompt)),
                ])]),
            ),
            ("max_tokens", Json::number(2_000)),
            ("temperature", Json::number(0.0)),
        ]);
        let request = HttpRequest {
            method: "POST".to_string(),
            path: "/v1/chat/completions".to_string(),
            headers: HashMap::new(),
            body: body.encode().into_bytes(),
        };
        let response = inference_entry::handle(
            state,
            request,
            "/v1/chat/completions",
            ApiPrincipal::Internal,
        );
        if !(200..300).contains(&response.status) || response.body.is_empty() {
            continue;
        }
        let Ok(parsed) = Json::parse(&response.body) else {
            continue;
        };
        let content = parsed
            .get("choices")
            .and_then(Json::as_array)
            .and_then(|choices| choices.first())
            .and_then(|choice| choice.get("message"))
            .and_then(|message| message.get("content"))
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_string();
        if !content.trim().is_empty() {
            return Ok(content);
        }
    }
    Err("no judge group produced a response".to_string())
}

/* One judge round trip with a single strict retry; parse-level failures and
transport failures both surface as errors the caller backs off from. */
pub(crate) fn classify_with_judge(
    state: &Arc<AppState>,
    known: &[String],
    batch: &[String],
) -> Result<Vec<Classification>, String> {
    let prompt = judge_prompt(known, batch);
    let mut reply = ask_judge(state, &prompt);
    if reply.is_err() {
        reply = ask_judge(
            state,
            &format!("{prompt}\n\nOutput only the JSON array, nothing else."),
        );
    }
    reply.and_then(|content| parse_classifications(&content, batch, known))
}
