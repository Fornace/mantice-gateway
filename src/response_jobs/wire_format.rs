use super::*;

#[derive(Default)]
pub(super) struct BufferedEvents {
    pub resource: Option<Json>,
    pub policy: Option<HttpResponse>,
}

impl BufferedEvents {
    pub fn push(
        &mut self,
        state: &AppState,
        context: &Context,
        frame: &[u8],
        adapter: &mut provider_adapters::StreamAdapter,
        api: &str,
    ) -> Result<bool, String> {
        let Some(event) = transport::map_frame(state, context, frame, adapter, api)?
            .and_then(|mapped| mapped.event)
        else {
            return Ok(false);
        };
        let evidence = event.get("response").unwrap_or(&event).encode();
        if is_content_moderation_refusal(evidence.as_bytes()) {
            context.halt_recovery(state)?;
            self.policy = Some(content_policy_violation_error(evidence.as_bytes()));
        }
        if let Some(resource) = event.get("response") {
            // map_frame captured ownership and applied the stream adapter once.
            self.resource = Some(resource.clone());
        }
        if self.policy.is_some() {
            return Ok(true);
        }
        if event.get("type").and_then(Json::as_str) == Some("error") {
            return Err(
                "upstream Responses event reported an error; retrieve the existing job".into(),
            );
        }
        Ok(matches!(
            event.get("type").and_then(Json::as_str),
            Some(
                "response.completed"
                    | "response.failed"
                    | "response.incomplete"
                    | "response.cancelled"
            )
        ))
    }
}

pub(super) fn adapt_resource(
    prepared: &PreparedRequest,
    api: &str,
    mut value: Json,
) -> Result<Json, String> {
    if !matches!(
        value.get("status").and_then(Json::as_str),
        Some("queued" | "in_progress" | "completed" | "failed" | "incomplete" | "cancelled")
    ) {
        return Err("buffered Responses resource has an unknown lifecycle status".into());
    }
    let identity = ["id", "object", "status"].map(|field| value.get(field).cloned());
    if !is_content_moderation_refusal(value.encode().as_bytes()) {
        provider_adapters::adapt_response(
            &mut value,
            &provider_adapters::for_prepared(prepared),
            api,
        );
    }
    if ["id", "object", "status"].map(|field| value.get(field).cloned()) != identity {
        return Err("response adapter changed owned resource identity or lifecycle".into());
    }
    Ok(value)
}

pub(super) fn validate_terminal(event: &Json) -> Result<(), String> {
    let expected = match event.get("type").and_then(Json::as_str) {
        Some("response.completed") => "completed",
        Some("response.failed") => "failed",
        Some("response.incomplete") => "incomplete",
        Some("response.cancelled") => "cancelled",
        _ => return Ok(()),
    };
    if event
        .get("response")
        .and_then(|value| value.get("status"))
        .and_then(Json::as_str)
        != Some(expected)
    {
        return Err("Responses terminal event contradicts its resource lifecycle".into());
    }
    Ok(())
}

/// Snapshot events have no provider sequence number. Never manufacture a cursor
/// that a subsequent GET could incorrectly interpret in the provider's domain.
pub(super) fn snapshot_stream(value: Json, context: &Context) -> Result<(Vec<u8>, bool), String> {
    let (kind, terminal) = match value.get("status").and_then(Json::as_str) {
        Some("queued") => ("response.queued", false),
        Some("in_progress") => ("response.in_progress", false),
        Some("completed") => ("response.completed", true),
        Some("failed") => ("response.failed", true),
        Some("incomplete") => ("response.incomplete", true),
        Some("cancelled") => ("response.cancelled", true),
        _ => return Err("buffered Responses resource has an unknown lifecycle status".into()),
    };
    let mut bytes = Vec::new();
    let event = |kind: &str| object([("type", Json::string(kind)), ("response", value.clone())]);
    if !context.created_event() {
        bytes.extend_from_slice(
            format!(
                "event: response.created\ndata: {}\n\n",
                event("response.created").encode()
            )
            .as_bytes(),
        );
    }
    bytes
        .extend_from_slice(format!("event: {kind}\ndata: {}\n\n", event(kind).encode()).as_bytes());
    Ok((bytes, terminal))
}
