//! Strict image admission for explicitly evidence-bound callers. Text routing
//! keeps its existing behavior. No image is silently removed or byte-estimated.
use crate::*;

pub(crate) fn required(body: &Json) -> bool {
    body.get("require_image_accounting").and_then(Json::as_bool) == Some(true)
        && request_modalities(body).contains(&Modality::Image)
}

pub(crate) fn eligible(
    provider: &ProviderConfig,
    deployment: &DeploymentConfig,
    body: &Json,
) -> bool {
    if let Some(eligible) = plugin::active_plugin().image_eligible(provider, deployment, body) {
        return eligible;
    }
    if !required(body) {
        return true;
    }
    let declared = deployment
        .params
        .get("capabilities")
        .or_else(|| {
            deployment
                .params
                .get("model_card")
                .and_then(|card| card.get("capabilities"))
        })
        .and_then(|capabilities| capabilities.get("vision"))
        .and_then(Json::as_bool)
        == Some(true);
    provider.kind == "gemini"
        && declared
        && deployment_vision(deployment)
        && card_limit(
            &effective_model_card(&deployment.params, &deployment.upstream_model),
            "max_input_tokens",
        )
        .is_some()
}

pub(crate) fn check(
    candidate: &Candidate,
    prepared: &PreparedRequest,
    body: &Json,
) -> Result<(), String> {
    if let Some(result) = plugin::active_plugin().check_image(candidate, prepared, body) {
        return result;
    }
    if !required(body) {
        return Ok(());
    }
    let limit = candidate.input_limit.ok_or("image input limit missing")?;
    let count = prepare::gemini_image_input::native_count(prepared)?;
    if count > limit {
        return Err(format!(
            "image_context_exceeded: {count} input tokens exceeds {limit}"
        ));
    }
    Ok(())
}
