use super::*;
use upstream_http::{Error, StreamControl, StreamEvent};

// A non-network marker prevents core fallbacks from bypassing the owning runtime.
const EXECUTION: &str = "mantice-plugin://execute";

pub(crate) fn is_execution(prepared: &PreparedRequest) -> bool {
    prepared.url == EXECUTION
}

pub(super) fn shape_name(shape: ClientShape) -> Option<&'static str> {
    match shape {
        ClientShape::OpenAiChat => Some("openai_chat"),
        ClientShape::OpenAiResponses => Some("openai_responses"),
        ClientShape::Anthropic => Some("anthropic_messages"),
        ClientShape::ImageGeneration => Some("openai_images"),
        _ => None,
    }
}

pub(super) fn prepare(
    input: plugin::PrepareRequest<'_>,
    supports: bool,
) -> Result<PreparedRequest, String> {
    let shape = input.shape;
    if !supports {
        return Err("plugin does not support this request shape".into());
    }
    let mut request = input.body.clone();
    let Json::Object(fields) = &mut request else {
        return Err("request must be an object".into());
    };
    fields.insert("model".into(), Json::string(input.model));
    Ok(PreparedRequest {
        url: EXECUTION.into(),
        method: "POST".into(),
        headers: vec![(
            "X-Mantice-Shape".into(),
            shape_name(shape).expect("supported shape").into(),
        )],
        body: request.encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: match shape {
            ClientShape::Anthropic => "anthropic",
            _ => "openai",
        }
        .into(),
        adapter: None,
    })
}

type WireRequest = (Vec<(String, String)>, Vec<u8>);

fn wire(
    input: plugin::TransportRequest<'_>,
    endpoint: &client::Endpoint,
) -> Result<WireRequest, Error> {
    let mut envelope = client::account(input.config)
        .map_err(Error::InvalidRequest)?
        .as_object()
        .cloned()
        .expect("account object");
    let request = Json::parse(&input.prepared.body).map_err(Error::InvalidRequest)?;
    let shape = input
        .prepared
        .headers
        .iter()
        .find(|(name, _)| name == "X-Mantice-Shape")
        .map(|(_, value)| value)
        .ok_or_else(|| Error::InvalidRequest("missing plugin shape".into()))?;
    let stream = request
        .get("stream")
        .and_then(Json::as_bool)
        .unwrap_or(false);
    let mut config = provider_to_json(input.config)
        .as_object()
        .cloned()
        .expect("provider object");
    config.remove("credential");
    envelope.extend([
        ("model".into(), Json::string(input.model)),
        ("shape".into(), Json::string(shape)),
        ("stream".into(), Json::Bool(stream)),
        ("config".into(), Json::Object(config)),
        ("request".into(), request),
    ]);
    let mut headers = endpoint.headers();
    headers.extend([
        ("Content-Type".into(), "application/json".into()),
        ("X-Mantice-Shape".into(), shape.clone()),
        ("X-Mantice-Stream".into(), stream.to_string()),
    ]);
    Ok((headers, Json::Object(envelope).encode().into_bytes()))
}

pub(super) fn buffered(
    input: plugin::TransportRequest<'_>,
    endpoint: &client::Endpoint,
    alive: &mut dyn FnMut() -> bool,
) -> plugin::TransportResult {
    let (headers, body) = wire(input, endpoint)?;
    upstream_http::request_with_probe(
        "POST",
        &format!("{}/v1/execute", endpoint.url),
        &headers,
        &body,
        input.timeout_ms,
        input.connect_timeout_ms,
        input.limits,
        alive,
    )
}

pub(super) fn stream(
    input: plugin::TransportRequest<'_>,
    endpoint: &client::Endpoint,
    on_chunk: &mut dyn FnMut(StreamEvent) -> StreamControl,
) -> plugin::TransportResult {
    let (headers, body) = wire(input, endpoint)?;
    let mut wrong_type = false;
    let result = upstream_http::request_stream(
        "POST",
        &format!("{}/v1/execute", endpoint.url),
        &headers,
        &body,
        input.timeout_ms,
        input.connect_timeout_ms,
        input
            .limits
            .with_body_limit(repo::MANIFEST_LIMIT)
            .relay_sse(),
        &mut |event| {
            if let StreamEvent::Headers {
                status,
                content_type,
            } = &event
                && client::good(*status)
                && !upstream_http::is_sse_content_type(content_type)
            {
                wrong_type = true;
                return StreamControl::Complete;
            }
            on_chunk(event)
        },
    );
    if wrong_type {
        return Err(Error::InvalidRequest(
            "plugin stream must be text/event-stream".into(),
        ));
    }
    result
}
