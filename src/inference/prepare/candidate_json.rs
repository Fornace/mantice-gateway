//! One JSON candidate request: deployment params, repairs, capability
//! gates and native-Anthropic passthrough selection.

use super::native::prepare_native_anthropic;
use super::*;

pub(crate) fn prepare_json_request(
    config: &ProviderConfig,
    candidate: &Candidate,
    shape: ClientShape,
    model: &str,
    body: &Json,
    chat_adapter: bool,
    session_key: Option<&str>,
) -> Result<PreparedRequest, String> {
    prepare_candidate_request(
        config,
        candidate,
        shape,
        model,
        body,
        chat_adapter,
        session_key,
        None,
        None,
    )
}

/// Shape, gate and prepare one JSON candidate request. `native` carries the
/// original Anthropic body for native passthrough on anthropic-kind routes;
/// it survives only the protections described below (F3/F4/F5).
#[allow(clippy::too_many_arguments)]
pub(crate) fn prepare_candidate_request(
    config: &ProviderConfig,
    candidate: &Candidate,
    shape: ClientShape,
    model: &str,
    body: &Json,
    chat_adapter: bool,
    session_key: Option<&str>,
    native: Option<&Json>,
    client_anthropic_beta: Option<&str>,
) -> Result<PreparedRequest, String> {
    let params = &candidate.deployment.config.params;
    let mut effective = apply_deployment_params(shape, body, params)?;
    if let Json::Object(fields) = &mut effective {
        fields.remove("require_image_accounting");
        fields.remove("max_upstream_attempts");
        fields.remove("require_metering");
        fields.remove("max_cost_usd");
    }
    // Native Anthropic passthrough survives only while the converted body is
    // still an exact conversion of the original (F3): a context diet, a
    // rejection repair or a modality bridge that mutated it makes the
    // untouched native body stale, so the converted path takes over.
    // A streaming client also needs a natively streaming route (A2).
    let native_stream =
        native.is_some_and(|native| native.get("stream").and_then(Json::as_bool) == Some(true));
    let mut native = native.filter(|native| {
        (config.kind == "anthropic"
            || plugin::active_plugin().native_anthropic_request(config) == Some(true))
            && (!native_stream || candidate.delivery == DeliveryStrategy::Native)
            && anthropic_openai::to_upstream_openai(ClientShape::Anthropic, Some((*native).clone()))
                .ok()
                .and_then(|(_, converted)| converted)
                .is_some_and(|converted| converted == *body)
    });
    // A previous suspicious total-input observation can supply a heuristic
    // ceiling. This is not a model-card limit or proof of content truncation.
    // See docs/gateway-reliability-invariant.md.
    if shape != ClientShape::SystemOne
        && !routing::image_admission::required(body)
        && let Some(ceiling) = observed_input_ceiling(&candidate_route_key(candidate, model))
        && let Some(report) = context_diet::fit_input(&mut effective, ceiling, ceiling / 10)
    {
        eprintln!(
            "context diet: group={} model={model} reason=observed_truncation {}",
            candidate.group,
            report.header_value()
        );
        native = None;
    }
    let adapter = provider_adapters::for_model(&candidate.provider, model);
    if !adapter.supports_tools() && provider_adapters::request_uses_tools(&effective) {
        return Err(format!(
            "route {model} cannot carry tool calls: its adapter has no native tool translation"
        ));
    }
    if (!adapter.supports_vision() || provider_adapters::collapses_to_text(&adapter))
        && provider_adapters::request_has_non_text_parts(&effective)
    {
        return Err(format!(
            "route {model} cannot carry non-text content: measured to mishandle \
it, or collapses the conversation to a single text turn"
        ));
    }
    if let Some(native) = native {
        return prepare_native_anthropic(candidate, config, model, native, client_anthropic_beta);
    }
    // Image settings belong to the selected image adapter, not chat reasoning
    // repair: it must validate caller intent rather than replace or drop it.
    if !matches!(
        shape,
        ClientShape::ImageGeneration | ClientShape::ImageEdit | ClientShape::SystemOne
    ) {
        apply_route_effort(&mut effective, &candidate.deployment.config.id)?;
        apply_route_reasoning(
            shape,
            &mut effective,
            params,
            &candidate.group,
            &config.id,
            model,
        );
        apply_model_card_defaults(shape, &mut effective, params, model);
        rewrite_unsupported_roles(&mut effective, params, model);
        strip_unsupported_sampling(&mut effective, params, model);
        if let Some(limit) = candidate.capability_limit {
            clamp_output_tokens(&mut effective, limit);
        }
    }
    if let Json::Object(fields) = &mut effective {
        match candidate.delivery {
            DeliveryStrategy::Native => {}
            DeliveryStrategy::BufferedToStream => {
                fields.insert("stream".to_string(), Json::Bool(false));
            }
            DeliveryStrategy::StreamToBuffered => {
                fields.insert("stream".to_string(), Json::Bool(true));
            }
        }
    }
    if shape == ClientShape::Anthropic
        && plugin::active_plugin().native_anthropic_request(config) == Some(true)
    {
        let max_tokens = requested_output_cap(&effective).unwrap_or(4096);
        let mut native =
            crate::prepare::anthropic_chat::anthropic_chat_request(model, &effective, max_tokens)?;
        if let (Json::Object(fields), Some(stream)) = (&mut native, effective.get("stream")) {
            fields.insert("stream".into(), stream.clone());
        }
        effective = native;
    }
    let mut prepared = if config.kind == "gemini"
        && routing::image_admission::required(body)
        && shape == ClientShape::OpenAiChat
    {
        prepare::prepare_gemini_counted(config, model, &effective)?
    } else {
        prepare_request(config, shape, model, &effective, chat_adapter, session_key)?
    };
    // Capability gating happens before native preparation so an unsupported
    // multi-megabyte transcript is never copied into the wrong wire shape.
    // The wire request and vision check own/use everything needed from this
    // candidate copy. Release it before a JSON-transforming adapter parses
    // another full representation of the wire body.
    drop(effective);
    if plugin_servers::transport::is_execution(&prepared) {
        return Ok(prepared);
    }
    let api = provider_adapters::upstream_api(&prepared, shape);
    provider_adapters::adapt_request_body(&mut prepared.body, &adapter, &api);
    provider_adapters::adapt_request_transport(&mut prepared, config, &adapter, &api)?;
    let adapter = if config.kind == "gemini" && prepared.provider_shape == "openai" {
        provider_adapters::with_gemini_reasoning(adapter)?
    } else {
        adapter
    };
    prepared.adapter = Some(adapter);
    Ok(prepared)
}

#[cfg(test)]
mod tests;
