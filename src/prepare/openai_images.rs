//! Native OpenAI Images JSON endpoints.
use crate::*;

mod options;
pub(crate) use options::openai_image_catalog;

pub fn prepare_openai_image(
    config: &ProviderConfig,
    shape: ClientShape,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let options = options::validate(shape, model, body)?;
    let mut fields = options.fields;
    fields.insert("model".into(), Json::string(model));
    fields.insert("prompt".into(), Json::string(options.prompt));
    if let Some(user) = body.get("user") {
        fields.insert("user".into(), user.clone());
    }
    let path = if shape == ClientShape::ImageEdit {
        fields.insert(
            "images".into(),
            Json::Array(
                options
                    .references
                    .into_iter()
                    .map(|url| object([("image_url", Json::string(url))]))
                    .collect(),
            ),
        );
        if let Some(mask) = options.mask {
            fields.insert("mask".into(), object([("image_url", Json::string(mask))]));
        }
        "/images/edits"
    } else {
        "/images/generations"
    };
    let base_url = resolved_provider_base_url(config)?;
    let mut headers = vec![("Content-Type".into(), "application/json".into())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!("{}{path}", base_url.trim_end_matches('/')),
        method: "POST".into(),
        headers,
        body: Json::Object(fields).encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "openai".into(),
        adapter: None,
    })
}
