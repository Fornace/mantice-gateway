use crate::*;
/* Model intelligence: turns provider discovery into capability cards and
automatic version upgrades. A background pass (on new models, plus daily)
asks one cheap routed model how each newly seen model id relates to the
deployed ones, inherits a capability card from the closest family, and,
when auto_version_bump is enabled, rewrites every deployment of an older
version onto the newest one, provider spelling honored. The LLM decides
relationships; deterministic parsing only vetoes clear contradictions. */

pub(crate) const CLASSIFY_BATCH: usize = 6;
pub(crate) const CLASSIFY_BACKOFF_SECONDS: u64 = 21_600;
pub(crate) const SETTING_AUTO_BUMP: &str = "auto_version_bump";

pub(crate) struct Classification {
    pub(crate) new_model: String,
    pub(crate) successor_of: Option<String>,
    pub(crate) card_family: Option<String>,
}

pub(crate) struct PassState {
    pub(crate) running: bool,
    pub(crate) last_pass_at: u64,
    pub(crate) last_duration_ms: u64,
    pub(crate) last_summary: Option<Json>,
}

pub(crate) fn pass_state() -> &'static Mutex<PassState> {
    static STATE: OnceLock<Mutex<PassState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Mutex::new(PassState {
            running: false,
            last_pass_at: 0,
            last_duration_ms: 0,
            last_summary: None,
        })
    })
}

pub(crate) fn classify_backoff() -> &'static Mutex<HashMap<String, u64>> {
    static BACKOFF: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
    BACKOFF.get_or_init(|| Mutex::new(HashMap::new()))
}

/* Parse "<family><major[.minor…]>[suffix]" where the version starts at a digit
not preceded by another alphanumeric. Returns None for ids (k3, acme) whose
naming carries no parsable version; those trust the LLM judge instead. */
pub(crate) fn parse_versioned(name: &str) -> Option<(String, Vec<u64>, String)> {
    let bytes = name.as_bytes();
    for index in 0..bytes.len() {
        if !bytes[index].is_ascii_digit() || (index > 0 && bytes[index - 1].is_ascii_alphanumeric())
        {
            continue;
        }
        let mut version = Vec::new();
        let mut cursor = index;
        loop {
            let mut digits = cursor;
            while digits < bytes.len() && bytes[digits].is_ascii_digit() {
                digits += 1;
            }
            version.push(name[cursor..digits].parse::<u64>().ok()?);
            cursor = digits;
            if cursor + 1 < bytes.len()
                && bytes[cursor] == b'.'
                && bytes[cursor + 1].is_ascii_digit()
            {
                cursor += 1;
            } else {
                break;
            }
        }
        let family = name[..index].trim_end_matches(['-', '_', '.']).to_string();
        if family.is_empty() {
            return None;
        }
        return Some((family, version, name[cursor..].to_string()));
    }
    None
}

/* The deterministic veto: only reject an LLM successor claim when BOTH ids
parse cleanly and clearly contradict it (different family, non-newer
version, or a variant suffix change). Unparseable names are trusted. */
pub(crate) fn contradicts_successor(old: &str, new: &str) -> bool {
    let (old, new) = (model_basename(old), model_basename(new));
    match (parse_versioned(&old), parse_versioned(&new)) {
        (
            Some((old_family, old_version, old_suffix)),
            Some((new_family, new_version, new_suffix)),
        ) => old_family != new_family || old_suffix != new_suffix || new_version <= old_version,
        _ => false,
    }
}

/* GLM-5.3 and newer reject disabled thinking; migrating a deployment onto
them must lift any disable flag, mirroring the editor's migration. */
pub(crate) fn requires_enabled_thinking(model: &str) -> bool {
    matches!(parse_versioned(model),
        Some((family, version, _)) if family == "glm" && version >= vec![5, 3])
}

pub(crate) fn thinking_disabled(value: &Json) -> bool {
    value
        .get("thinking")
        .and_then(|thinking| thinking.get("type"))
        .and_then(Json::as_str)
        == Some("disabled")
}

pub(crate) fn migrate_params_for(upstream_model: &str, params: &mut Json) {
    if !requires_enabled_thinking(upstream_model) {
        return;
    }
    let extra_disabled = params.get("extra_body").map(thinking_disabled) == Some(true);
    if !thinking_disabled(params) && !extra_disabled {
        return;
    }
    if let Json::Object(fields) = params {
        fields.insert("reasoning_effort".to_string(), Json::string("low"));
        fields.insert(
            "thinking".to_string(),
            object([("type", Json::string("enabled"))]),
        );
        if let Some(Json::Object(extra)) = fields.get_mut("extra_body") {
            extra.insert(
                "thinking".to_string(),
                object([("type", Json::string("enabled"))]),
            );
        }
    }
}

/* A family without a builtin profile inherits its own stored card, so a
chain (6.2 from 6.1 from 5.6) keeps real limits instead of a generic zero. */
pub(crate) fn inherit_card(family: &str) -> Json {
    let lowercase = family.to_ascii_lowercase();
    let builtin = known_model_profile(normalize_family(&lowercase)).is_some();
    let mut card = match builtin {
        true => builtin_model_card(family),
        false => inventory_card(family).unwrap_or_else(|| builtin_model_card(family)),
    };
    if let Json::Object(fields) = &mut card {
        fields.insert(
            "source".to_string(),
            Json::string(format!("inherited:{family}")),
        );
    }
    card
}

/* Cards first, then version bumps. Bumps publish through the same guarded
path as the admin editor: serialized writers, transition validation,
durable replace, snapshot swap, live event, recorded row. */
pub(crate) fn apply_classifications(state: &Arc<AppState>, rows: &[Classification]) -> Json {
    let _update = state.routing_update.lock().expect("routing update lock");
    if !state.generation.background_enabled() {
        return object([
            ("classified", Json::number(0)),
            ("cards_created", Json::number(0)),
            ("bumps", Json::Array(Vec::new())),
        ]);
    }
    let mut cards_created = 0;
    for row in rows {
        let _ = state.db.record_classification(
            &row.new_model,
            row.card_family.as_deref(),
            row.successor_of.as_deref(),
        );
        let Some(family) = &row.card_family else {
            continue;
        };
        if row.new_model == model_basename(family) {
            continue;
        }
        let card = inherit_card(family);
        let _ = state
            .db
            .upsert_model_card(&row.new_model, &card.encode(), family, "llm-inherit");
        remember_inventory_card(&row.new_model, card);
        cards_created += 1;
        eprintln!(
            "[model-intelligence] card for {} inherited from {}",
            row.new_model, family
        );
    }
    let bumps = adopt_new_versions(state);
    object([
        ("classified", Json::number(rows.len() as u64)),
        ("cards_created", Json::number(cards_created)),
        (
            "bumps",
            Json::Array(bumps.into_iter().map(Json::string).collect()),
        ),
    ])
}

pub(crate) fn pending_models(state: &Arc<AppState>) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::new();
    for row in state.db.load_discovery(None).unwrap_or_default() {
        if let Some(model) = row.get("model_id").and_then(Json::as_str) {
            seen.insert(model_basename(model));
        }
    }
    for deployment in &state.routing.read().expect("routing lock").deployments {
        seen.insert(model_basename(&deployment.upstream_model));
    }
    let inventory = card_inventory_keys();
    let classified = state.db.classified_models().unwrap_or_default();
    seen.into_iter()
        .filter(|model| !inventory.contains(model) && !classified.contains(model))
        .collect()
}

pub(crate) fn run_model_intelligence_pass(state: &Arc<AppState>, force: bool) -> Json {
    let empty = || {
        object([
            ("classified", Json::number(0)),
            ("cards_created", Json::number(0)),
            ("bumps", Json::Array(Vec::new())),
        ])
    };
    let pending = pending_models(state);
    if pending.is_empty() {
        if !state.generation.background_enabled() {
            return empty();
        }
        let _update = state.routing_update.lock().expect("routing update lock");
        let bumps = adopt_new_versions(state);
        return object([
            ("classified", Json::number(0)),
            ("cards_created", Json::number(0)),
            (
                "bumps",
                Json::Array(bumps.into_iter().map(Json::string).collect()),
            ),
        ]);
    }
    let known = {
        let routing = state.routing.read().expect("routing lock");
        let mut models: Vec<String> = routing
            .deployments
            .iter()
            .map(|deployment| model_basename(&deployment.upstream_model))
            .collect();
        models.sort();
        models.dedup();
        models
    };
    let now = unix_seconds();
    let mut classifications = Vec::new();
    for batch in pending.chunks(CLASSIFY_BATCH) {
        let batch = batch.to_vec();
        if !force {
            let backoff = classify_backoff().lock().expect("classify backoff lock");
            if batch.iter().all(|model| {
                backoff
                    .get(model)
                    .map(|at| now.saturating_sub(*at) < CLASSIFY_BACKOFF_SECONDS)
                    .unwrap_or(false)
            }) {
                continue;
            }
        }
        match classify_with_judge(state, &known, &batch) {
            Ok(rows) => {
                classifications.extend(rows);
            }
            Err(error) => {
                eprintln!(
                    "[model-intelligence] classification failed for {:?}: {error}",
                    batch
                );
                let mut backoff = classify_backoff().lock().expect("classify backoff lock");
                for model in &batch {
                    backoff.insert(model.clone(), now);
                }
            }
        }
    }
    if classifications.is_empty() {
        let _update = state.routing_update.lock().expect("routing update lock");
        let bumps = adopt_new_versions(state);
        return object([
            ("classified", Json::number(0)),
            ("cards_created", Json::number(0)),
            (
                "bumps",
                Json::Array(bumps.into_iter().map(Json::string).collect()),
            ),
        ]);
    }
    apply_classifications(state, &classifications)
}

pub(crate) fn spawn_model_intelligence_loop(state: Arc<AppState>) {
    if !env_flag("MODEL_INTELLIGENCE_ENABLED", true) {
        return;
    }
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(90));
        let poll = env_u64("MODEL_INTELLIGENCE_POLL_SECONDS", 600).max(30);
        let full = env_u64("MODEL_INTELLIGENCE_FULL_PASS_SECONDS", 86_400).max(poll);
        let mut last_full = 0_u64;
        loop {
            if state.shutting_down.load(Ordering::Relaxed) {
                break;
            }
            if !state.generation.background_enabled() {
                thread::sleep(Duration::from_secs(1));
                continue;
            }
            // Every poll adopts newly listed successors; the judge only runs
            // when unclassified models are pending or the full pass is due.
            let now = unix_seconds();
            let due = now.saturating_sub(last_full) >= full;
            let summary = run_model_intelligence_pass(&state, false);
            if due
                || summary.get("classified").and_then(Json::as_u64) != Some(0)
                || summary
                    .get("bumps")
                    .and_then(Json::as_array)
                    .is_some_and(|b| !b.is_empty())
            {
                eprintln!("[model-intelligence] pass complete: {}", summary.encode());
            }
            if due {
                last_full = now;
            }
            thread::sleep(Duration::from_secs(poll));
        }
    });
}
