//! Response-time capability derivation for `/v1/models` rows (plan M0).
//!
//! Every field here is derived when the catalog is served, from the loaded
//! routing registry, effective model cards, and compiled provider adapters.
//! Nothing is stored on model groups, so `routing_revision` never rotates
//! because of capability reporting and the deploy parity helper
//! (`canonical()` in deploy/ui/deploy-routing-ui-live.sh) compares an
//! unchanged routing document.
//!
//! `catalog_generated_at` is the unix timestamp of the routing registry
//! snapshot the catalog was last derived from: it is set when a snapshot is
//! applied (lazily at first read after startup, and inside
//! `apply_routing_snapshot` on every reload). It reflects registry load
//! time, not live edit time: edits between snapshot applies stay invisible
//! to the catalog until the next apply.

use crate::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// Input/output modalities for non-chat rows, keyed by class (known groups)
/// or mode (unknown groups), lowercase. Chat rows derive input from the
/// group's effective model cards instead.
fn non_chat_modalities(kind: &str) -> Option<(Vec<&'static str>, Vec<&'static str>)> {
    match kind {
        "image" => Some((vec!["text"], vec!["image"])),
        "image-edit" => Some((vec!["text", "image"], vec!["image"])),
        "video" | "video-edit" | "video-dubbing" => Some((vec!["text"], vec!["video"])),
        "transcription" => Some((vec!["audio"], vec!["text"])),
        "audio" | "speech" => Some((vec!["text"], vec!["audio"])),
        "embed" | "embedding" => Some((vec!["text"], vec![])),
        _ => None,
    }
}

pub(crate) fn group_class(group: &ModelGroup) -> Option<String> {
    if let Some(class) = plugin::active_plugin().model_class(group) {
        return Some(class.into());
    }
    if group.mode.eq_ignore_ascii_case("chat") {
        return None;
    }
    Some(group.mode.to_ascii_lowercase())
}

fn enabled_deployments<'a>(routing: &'a RoutingRegistry, group: &str) -> Vec<&'a DeploymentConfig> {
    routing
        .deployments
        .iter()
        .filter(|deployment| deployment.enabled && deployment.model_group == group)
        .collect()
}

/// What is actually known about one route's ability to read one modality.
///
/// Three states, not two. `Unknown` exists because the builtin family table
/// answers `vision: false` for any model it does not recognize, and says
/// nothing at all about audio or video, so a boolean would file a brand-new
/// multimodal model alongside a measured text-only one and send content to
/// neither. Absence of evidence is not evidence of absence, and this gateway
/// has already paid once for confusing them (`e17c9f4`).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ModalityEvidence {
    /// A card or an operator override says this route reads the modality.
    Reads,
    /// Nobody has described this model for this modality.
    Unknown,
    /// An operator override, a configured card, a learned inventory card, or a
    /// recognized family says this route does not read it.
    DoesNotRead,
}

fn capability_flag(value: &Json, key: &str) -> Option<bool> {
    value
        .get("capabilities")
        .and_then(|capabilities| capabilities.get(key))
        .and_then(Json::as_bool)
}

/// Evidence for one deployment and one modality, strongest source first: an
/// explicit `params.capabilities.<key>` override is an operator statement and
/// settles it either way; then the effective card; and a card that only exists
/// because the family table fell through to its generic profile says nothing.
///
/// Only image input has a family table behind it (`vision`), because that is
/// the only modality this gateway has ever carded. For audio and video an
/// unstated card is `Unknown`, never `DoesNotRead`: claiming a model cannot
/// hear because nobody wrote it down would be inventing evidence.
pub(crate) fn deployment_modality_evidence(
    deployment: &DeploymentConfig,
    modality: Modality,
) -> ModalityEvidence {
    let key = modality.card_capability();
    if let Some(override_value) = capability_flag(&deployment.params, key) {
        return if override_value {
            ModalityEvidence::Reads
        } else {
            ModalityEvidence::DoesNotRead
        };
    }
    let model = &deployment.upstream_model;
    let card = effective_model_card(&deployment.params, model);
    match capability_flag(&card, key) {
        Some(true) => ModalityEvidence::Reads,
        Some(false) if described_for(&deployment.params, model, modality) => {
            ModalityEvidence::DoesNotRead
        }
        _ => ModalityEvidence::Unknown,
    }
}

/// True when the card came from something that actually describes this model
/// for this modality: an operator card, a learned inventory card, or -- for
/// image input only -- a matched builtin family.
fn described_for(params: &Json, model: &str, modality: Modality) -> bool {
    if configured_model_card(params).is_some() || inventory_card(model).is_some() {
        return true;
    }
    modality == Modality::Image
        && known_model_profile(normalize_family(&model.to_ascii_lowercase())).is_some()
}

/// Combined evidence for every modality a request carries: one route must
/// carry all of them, so the weakest link decides.
pub(crate) fn deployment_carries(
    deployment: &DeploymentConfig,
    modalities: &BTreeSet<Modality>,
) -> ModalityEvidence {
    let mut combined = ModalityEvidence::Reads;
    for modality in modalities {
        match deployment_modality_evidence(deployment, *modality) {
            ModalityEvidence::DoesNotRead => return ModalityEvidence::DoesNotRead,
            ModalityEvidence::Unknown => combined = ModalityEvidence::Unknown,
            ModalityEvidence::Reads => {}
        }
    }
    combined
}

/// Positive image evidence only. `/v1/models` advertises image input on this,
/// so the catalog keeps claiming a modality only where something claims it.
pub fn deployment_vision(deployment: &DeploymentConfig) -> bool {
    deployment_modality_evidence(deployment, Modality::Image) == ModalityEvidence::Reads
}

/// Adapter tools evidence for one deployment, resolved against the live
/// provider store. `None` means the provider has no live entry, so the
/// group's row omits `supports_tools` instead of guessing.
fn deployment_tools(state: &AppState, deployment: &DeploymentConfig) -> Option<bool> {
    let providers = state.providers.read().expect("providers lock");
    let provider = providers.iter().find(|provider| {
        provider.config.read().expect("provider config lock").id == deployment.provider_id
    })?;
    Some(provider_adapters::for_model(provider, &deployment.upstream_model).supports_tools())
}

/// A deployment-level thinking toggle (`enable_thinking`, or
/// `thinking.type` with enabled/disabled values) proves both modes.
fn params_thinking_toggle(params: &Json) -> bool {
    params.get("enable_thinking").is_some()
        || params
            .get("extra_body")
            .and_then(|body| body.get("enable_thinking"))
            .is_some()
        || params
            .get("thinking")
            .and_then(|thinking| thinking.get("type"))
            .is_some()
        || params
            .get("extra_body")
            .and_then(|body| body.get("thinking"))
            .and_then(|thinking| thinking.get("type"))
            .is_some()
}

fn thinking_fields(deployments: &[&DeploymentConfig]) -> Option<Json> {
    let mut modes: BTreeSet<&str> = BTreeSet::new();
    let mut efforts: BTreeSet<String> = BTreeSet::new();
    for deployment in deployments {
        let card = provider_model_card(
            &deployment.params,
            &deployment.provider_id,
            &deployment.upstream_model,
        );
        if let Some(reasoning) = card.get("reasoning") {
            match reasoning.get("mode").and_then(Json::as_str) {
                Some("hybrid") => {
                    modes.insert("enabled");
                    modes.insert("disabled");
                }
                Some("always_on") => {
                    modes.insert("enabled");
                }
                _ => {}
            }
            match reasoning.get("toggle_parameter").and_then(Json::as_str) {
                Some("thinking.type") | Some("enable_thinking") => {
                    modes.insert("enabled");
                    modes.insert("disabled");
                }
                _ => {}
            }
            if let Some(list) = reasoning.get("efforts").and_then(Json::as_array) {
                for effort in list.iter().filter_map(Json::as_str) {
                    efforts.insert(effort.to_string());
                }
            }
        }
        // Deployment params that pin a reasoning effort prove thinking is
        // applicable; a thinking toggle proves it can be turned on and off.
        if deployment.params.get("reasoning_effort").is_some() {
            modes.insert("enabled");
        }
        if params_thinking_toggle(&deployment.params) {
            modes.insert("enabled");
            modes.insert("disabled");
        }
    }
    let mut fields = Vec::new();
    if !modes.is_empty() {
        fields.push((
            "modes",
            Json::Array(modes.into_iter().map(Json::string).collect()),
        ));
    }
    if !efforts.is_empty() {
        fields.push((
            "efforts",
            Json::Array(efforts.into_iter().map(Json::string).collect()),
        ));
    }
    (!fields.is_empty()).then(|| object(fields))
}

/// Capability fields for one `/v1/models` row (a public group or an alias
/// resolving to one). Omitted keys mean "no evidence", never a silent
/// default.
pub(crate) fn capability_fields(
    state: &AppState,
    routing: &RoutingRegistry,
    group: &ModelGroup,
) -> Vec<(&'static str, Json)> {
    let deployments = enabled_deployments(routing, &group.name);
    let mut fields = vec![("mode", Json::string(&group.mode))];
    let all_use = |model: &str| {
        !deployments.is_empty()
            && deployments
                .iter()
                .all(|deployment| deployment.upstream_model == model)
    };
    let ideogram = all_use(IDEOGRAM_EDIT_MODEL);
    let seedream = all_use(SEEDREAM_EDIT_MODEL);
    let flux3 = all_use(FLUX3_EDIT_MODEL);
    let class = if ideogram || seedream || flux3 {
        Some("image-edit".to_string())
    } else {
        group_class(group)
    };
    if ideogram {
        fields.extend(ideogram_catalog_fields());
    }
    if seedream {
        fields.extend(seedream_catalog_fields());
    }
    if flux3 {
        fields.extend(flux3_catalog_fields());
    }
    if let Some(class) = &class {
        fields.push(("class", Json::string(class)));
    }
    if group.mode.eq_ignore_ascii_case("systemone") {
        fields.extend(systemone::catalog_fields(routing, &group.name));
    } else if group.mode.eq_ignore_ascii_case("chat") {
        let mut input = vec!["text"];
        if deployments
            .iter()
            .any(|deployment| deployment_vision(deployment))
        {
            input.push("image");
        }
        fields.push((
            "input_modalities",
            Json::Array(input.into_iter().map(Json::string).collect()),
        ));
        fields.push(("output_modalities", Json::Array(vec![Json::string("text")])));
        fields.push(("modalities_evidence", Json::string("cards")));
        if let Some(thinking) = thinking_fields(&deployments) {
            fields.push(("thinking", thinking));
        }
    } else if let Some(kind) = class.as_deref()
        && let Some((input, output)) = non_chat_modalities(kind)
    {
        fields.push((
            "input_modalities",
            Json::Array(input.into_iter().map(Json::string).collect()),
        ));
        fields.push((
            "output_modalities",
            Json::Array(output.into_iter().map(Json::string).collect()),
        ));
        fields.push(("modalities_evidence", Json::string("table")));
    }
    for (key, value) in image_catalog_fields(state, routing, group) {
        fields.retain(|(existing, _)| *existing != key);
        fields.push((key, value));
    }
    // Any enabled deployment whose adapter declares tools wins for the
    // group (reactive failover picks the route); the key is omitted when no
    // deployment resolves against a live provider.
    let mut tools_evidence: Option<bool> = None;
    for deployment in &deployments {
        match deployment_tools(state, deployment) {
            Some(true) => {
                tools_evidence = Some(true);
                break;
            }
            Some(false) if tools_evidence.is_none() => tools_evidence = Some(false),
            _ => {}
        }
    }
    if let Some(tools) = tools_evidence {
        fields.push(("supports_tools", Json::Bool(tools)));
    }
    fields
}

static CATALOG_GENERATED_AT: AtomicU64 = AtomicU64::new(0);

/// Called from `apply_routing_snapshot`: the catalog now reflects this
/// snapshot, so stamp it.
pub(crate) fn mark_catalog_generated() {
    CATALOG_GENERATED_AT.store(unix_seconds(), Ordering::Relaxed);
}

/// Timestamp of the registry snapshot the catalog derives from, set lazily
/// at first read when no snapshot was applied yet in this process.
pub(crate) fn catalog_generated_at() -> u64 {
    let now = unix_seconds();
    match CATALOG_GENERATED_AT.compare_exchange(0, now, Ordering::Relaxed, Ordering::Relaxed) {
        Ok(_) => now,
        // Compare-exchange only fails when the slot holds a real stamp.
        Err(previous) => previous,
    }
}
