//! Model-specific System One limits are registry metadata, never wire fields.
use super::*;

pub(crate) fn input_limit(params: &Json, long_context: bool) -> Option<u64> {
    let key = if long_context {
        "long_context"
    } else {
        "context"
    };
    params
        .get("systemone")?
        .get(key)?
        .get("per_request_context")?
        .as_u64()
        .filter(|limit| *limit > 0)
}

pub(crate) fn catalog_fields(routing: &RoutingRegistry, group: &str) -> Vec<(&'static str, Json)> {
    let deployments = routing
        .deployments
        .iter()
        .filter(|deployment| deployment.enabled && deployment.model_group == group)
        .collect::<Vec<_>>();
    let mut input = vec![Json::string("text")];
    if deployments
        .iter()
        .any(|deployment| routing::deployment_vision(deployment))
    {
        input.push(Json::string("image"));
    }
    let routes = deployments
        .iter()
        .filter_map(|deployment| {
            let descriptor = deployment.params.get("systemone")?;
            let mut fields = descriptor.as_object()?.clone();
            fields.insert("deployment_id".into(), Json::string(&deployment.id));
            fields.insert(
                "upstream_model".into(),
                Json::string(&deployment.upstream_model),
            );
            Some(Json::Object(fields))
        })
        .collect();
    vec![
        ("input_modalities", Json::Array(input)),
        ("output_modalities", Json::Array(vec![Json::string("json")])),
        ("modalities_evidence", Json::string("cards")),
        ("systemone", object([("routes", Json::Array(routes))])),
    ]
}
