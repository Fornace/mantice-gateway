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
        ClientShape::ImageEdit => Some("openai_images_edit"),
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
    let mut headers = vec![(
        "X-Mantice-Shape".into(),
        shape_name(shape).expect("supported shape").into(),
    )];
    if let Some(key) = input.session_key {
        headers.push(("X-Mantice-Session-Key".into(), key.into()));
    }
    Ok(PreparedRequest {
        url: EXECUTION.into(),
        method: "POST".into(),
        headers,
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

/// Preserve repeated image order and filename/type metadata in the JSON envelope.
pub(crate) fn edit_upload(body: &[u8], content_type: &str) -> Result<Json, String> {
    let mut fields = BTreeMap::new();
    let mut images = Vec::new();
    for part in parse_multipart(body, content_type)? {
        if let Some(filename) = part.filename.as_deref() {
            let upload = object([
                ("filename", Json::string(filename)),
                ("content_type", Json::string(media_content_type(&part))),
                ("b64_json", Json::string(base64_encode(&part.data))),
            ]);
            match part.name.as_str() {
                "image" | "image[]" | "images" | "images[]" => images.push(upload),
                "mask" if !fields.contains_key("mask") => {
                    fields.insert("mask".into(), upload);
                }
                _ => return Err(format!("unexpected image edit file field {}", part.name)),
            }
        } else {
            let value =
                std::str::from_utf8(&part.data).map_err(|_| "upload field must be UTF-8")?;
            if matches!(
                part.name.as_str(),
                "images" | "mask" | "image" | "image[]" | "images[]"
            ) {
                return Err("image and mask multipart fields must be files".into());
            }
            if fields.insert(part.name, Json::string(value)).is_some() {
                return Err("duplicate image edit field".into());
            }
        }
    }
    if images.is_empty() {
        return Err("image edit requires an image upload".into());
    }
    fields.insert("images".into(), Json::Array(images));
    Ok(Json::Object(fields))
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
    if let Some((_, key)) = input
        .prepared
        .headers
        .iter()
        .find(|(k, _)| k == "X-Mantice-Session-Key")
    {
        envelope.insert("sessionKey".into(), Json::string(key));
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_edit_envelope_keeps_order_mask_and_media_metadata() {
        let upload = edit_upload(b"--b\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"one.png\"\r\nContent-Type: image/png\r\n\r\n\x00\xff\r\n--b\r\nContent-Disposition: form-data; name=\"image[]\"; filename=\"two.jpg\"\r\nContent-Type: image/jpeg\r\n\r\nsecond\r\n--b\r\nContent-Disposition: form-data; name=\"mask\"; filename=\"mask.png\"\r\nContent-Type: image/png\r\n\r\nmask\r\n--b\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nedit\r\n--b--\r\n", "multipart/form-data; boundary=b").unwrap();
        let config = provider_from_json(&object([
            ("id", Json::string("account")),
            ("kind", Json::string("test")),
            ("protocol", Json::string("plugin")),
            ("base_url", Json::string("plugin://test")),
            ("plugin_id", Json::string("test")),
        ]))
        .unwrap();
        let prepared = PreparedRequest {
            url: EXECUTION.into(),
            method: "POST".into(),
            headers: vec![(
                "X-Mantice-Shape".into(),
                shape_name(ClientShape::ImageEdit).unwrap().into(),
            )],
            body: upload.encode().into_bytes(),
            direct: true,
            legacy_completion_chat_adapter: false,
            provider_shape: "openai".into(),
            adapter: None,
        };
        let endpoint = client::Endpoint::new("http://127.0.0.1:8080", "", false).unwrap();
        let (_, encoded) = wire(
            plugin::TransportRequest {
                config: &config,
                prepared: &prepared,
                model: "edit-model",
                timeout_ms: 1000,
                connect_timeout_ms: 1000,
                limits: UpstreamHttpLimits::default(),
            },
            &endpoint,
        )
        .unwrap();
        let envelope = Json::parse(&encoded).unwrap();
        assert_eq!(text(&envelope, "shape"), "openai_images_edit");
        assert_eq!(text(&envelope, "model"), "edit-model");
        let request = envelope.get("request").unwrap();
        let images = items(request, "images");
        assert_eq!(images.len(), 2);
        assert_eq!(text(&images[0], "b64_json"), "AP8=");
        assert_eq!(text(&images[1], "filename"), "two.jpg");
        assert_eq!(text(&images[1], "content_type"), "image/jpeg");
        assert_eq!(text(request.get("mask").unwrap(), "b64_json"), "bWFzaw==");
        assert_eq!(text(request, "prompt"), "edit");
    }
}
