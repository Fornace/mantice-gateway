//! Image capabilities derived from the exact model adapters in the live route chain.
use crate::*;

pub(crate) fn image_catalog_fields(
    state: &AppState,
    routing: &RoutingRegistry,
    group: &ModelGroup,
) -> Vec<(&'static str, Json)> {
    if group.mode != "image" {
        return Vec::new();
    }
    let chain = routing_group_chain(routing, &group.name);
    let providers = state.providers.read().expect("providers lock");
    let mut routes = Vec::new();
    let mut common: Option<BTreeSet<String>> = None;
    let mut can_edit = false;
    for (name, depth) in chain {
        for deployment in routing
            .deployments
            .iter()
            .filter(|d| d.enabled && d.model_group == name)
        {
            let Some(provider) = providers.iter().find(|p| {
                p.config.read().expect("provider config lock").id == deployment.provider_id
            }) else {
                continue;
            };
            let config = provider.config.read().expect("provider config lock");
            let model = deployment.upstream_model.as_str();
            let mut contract = if let Some(contract) =
                plugin::active_plugin().image_capabilities(&config, model)
            {
                contract
            } else if config.kind == "gemini" {
                let contract = gemini_images::catalog_fields(model);
                if matches!(contract, Json::Null) {
                    object([
                        ("supported", Json::Bool(false)),
                        (
                            "reason",
                            Json::string("no documented Gemini image model contract"),
                        ),
                    ])
                } else {
                    contract
                }
            } else if config.kind == "fal" && model == IDEOGRAM_EDIT_MODEL {
                ideogram_contract()
            } else if config.kind == "fal" && model == SEEDREAM_EDIT_MODEL {
                seedream_contract()
            } else if config.kind == "fal" && model == FLUX3_EDIT_MODEL {
                flux3_contract()
            } else if config.kind == "fal" && model == "meta/muse-image/edit" {
                muse_contract()
            } else if deployment.provider_id == HIGGSFIELD_PROVIDER {
                higgsfield_contract()
            } else if model == "reve-image" {
                object([
                    ("supported", Json::Bool(false)),
                    (
                        "reason",
                        Json::string(
                            "configured Reve API redirects to its web app; no current image API contract",
                        ),
                    ),
                ])
            } else if config.protocol == "openai" {
                openai_image_catalog(model)
            } else {
                object([
                    ("supported", Json::Bool(false)),
                    (
                        "reason",
                        Json::string("no documented image option mapping for this model"),
                    ),
                ])
            };
            let Some(fields) = contract.as_object() else {
                continue;
            };
            let parameters = fields
                .get("parameters")
                .or_else(|| fields.get("supported_parameters"))
                .and_then(Json::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(Json::as_str)
                        .map(str::to_string)
                        .collect::<BTreeSet<_>>()
                });
            if let Some(parameters) = parameters.filter(|parameters| !parameters.is_empty())
                && fields.get("supported").and_then(Json::as_bool) != Some(false)
            {
                common = Some(match common {
                    Some(common) => common.intersection(&parameters).cloned().collect(),
                    None => parameters,
                });
                can_edit = true;
            }
            if let Json::Object(fields) = &mut contract {
                fields.insert("provider_id".into(), Json::string(&deployment.provider_id));
                fields.insert("deployment_id".into(), Json::string(&deployment.id));
                fields.insert("model".into(), Json::string(model));
                fields.insert("group".into(), Json::string(&name));
                fields.insert("failover_depth".into(), Json::number(depth));
            }
            routes.push(contract);
        }
    }
    let mut fields = vec![
        ("image_options", object([("routes", Json::Array(routes))])),
        (
            "supported_parameters",
            Json::Array(
                common
                    .unwrap_or_default()
                    .into_iter()
                    .map(Json::string)
                    .collect(),
            ),
        ),
    ];
    if can_edit {
        fields.push(("input_modalities", strings(&["text", "image"])));
        fields.push(("modalities_evidence", Json::string("image_adapters")));
    }
    fields
}

fn ideogram_contract() -> Json {
    let mut fields = BTreeMap::new();
    for (key, value) in ideogram_catalog_fields() {
        fields.insert(key.into(), value);
    }
    fields.insert(
        "parameters".into(),
        fields
            .get("supported_parameters")
            .expect("Ideogram contract")
            .clone(),
    );
    fields.insert("qualities".into(), strings(IDEOGRAM_QUALITIES));
    fields.insert("max_input_images".into(), Json::number(IDEOGRAM_MAX_INPUTS));
    fields.insert(
        "n".into(),
        object([
            ("min", Json::number(1)),
            ("max", Json::number(IDEOGRAM_MAX_IMAGES)),
        ]),
    );
    fields.insert(
        "size".into(),
        fields
            .get("image_constraints")
            .and_then(|v| v.get("size"))
            .expect("Ideogram size contract")
            .clone(),
    );
    Json::Object(fields)
}

/// Higgsfield website-plan bridge: one 2K image per
/// request, references as multipart files or data URLs, aspect from `size` or
/// `aspect_ratio`. The bridge rejects anything else.
const HIGGSFIELD_PROVIDER: &str = "higgsfield-unlimited";

fn higgsfield_contract() -> Json {
    object([
        (
            "parameters",
            strings(&["prompt", "image_urls", "n", "size", "aspect_ratio"]),
        ),
        (
            "n",
            object([("min", Json::number(1)), ("max", Json::number(1))]),
        ),
        ("max_input_images", Json::number(8)),
        ("output_formats", strings(&["png"])),
        ("response_format", strings(&["url"])),
        (
            "size",
            object([
                ("mode", Json::string("provider_fixed_resolution")),
                (
                    "aspect_ratio",
                    strings(&[
                        "1:1", "4:5", "5:4", "3:4", "4:3", "2:3", "3:2", "9:16", "16:9", "21:9",
                    ]),
                ),
                ("max_long_side", Json::number(2752)),
            ]),
        ),
    ])
}

fn muse_contract() -> Json {
    object([
        (
            "parameters",
            strings(&[
                "prompt",
                "image_urls",
                "n",
                "num_images",
                "aspect_ratio",
                "output_format",
                "sync_mode",
                "response_format",
            ]),
        ),
        (
            "n",
            object([("min", Json::number(1)), ("max", Json::number(10))]),
        ),
        ("max_input_images", Json::number(10)),
        ("output_formats", strings(&["jpeg", "png", "webp"])),
        (
            "size",
            object([
                ("mode", Json::string("provider_fixed_resolution")),
                ("aspect_ratio", Json::string("1:16..16:1")),
            ]),
        ),
    ])
}

fn seedream_contract() -> Json {
    let mut fields = BTreeMap::new();
    for (key, value) in seedream_catalog_fields() {
        fields.insert(key.to_string(), value);
    }
    fields.insert(
        "parameters".into(),
        fields
            .get("supported_parameters")
            .expect("Seedream contract")
            .clone(),
    );
    Json::Object(fields)
}

fn flux3_contract() -> Json {
    let mut fields = BTreeMap::new();
    for (key, value) in flux3_catalog_fields() {
        fields.insert(key.to_string(), value);
    }
    fields.insert(
        "parameters".into(),
        fields
            .get("supported_parameters")
            .expect("FLUX 3 contract")
            .clone(),
    );
    Json::Object(fields)
}

fn strings(values: &[&str]) -> Json {
    Json::Array(values.iter().map(|value| Json::string(*value)).collect())
}
