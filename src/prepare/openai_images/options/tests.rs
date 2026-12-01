//! Mask passthrough on OpenAI image edits; requests without a mask stay unchanged.
use crate::*;

const PNG: &str = "data:image/png;base64,iVBORw0KGgo=";
const MASK: &str = "data:image/png;base64,TUFTSw==";

fn config() -> ProviderConfig {
    ProviderConfig {
        plugin_id: None,
        owner: None,
        id: "openai-test".into(),
        name: "OpenAI test".into(),
        kind: "openai".into(),
        protocol: "openai".into(),
        base_url: "https://api.openai.test/v1".into(),
        auth_kind: "none".into(),
        credential: Json::Null,
        adapters: BTreeMap::new(),
        timeout_ms: 0,
        enabled: true,
    }
}

fn body(extra: &str) -> Json {
    let text = format!(r#"{{"prompt":"fix the label","image_urls":["{PNG}"]{extra}}}"#);
    Json::parse(text.as_bytes()).expect("test body parses")
}

fn sent(prepared: &PreparedRequest) -> Json {
    Json::parse(&prepared.body).expect("prepared body parses")
}

#[test]
fn native_edit_without_mask_sends_no_mask() {
    let prepared = prepare_openai_image(
        &config(),
        ClientShape::ImageEdit,
        "gpt-image-2.5-sunburst",
        &body(""),
    )
    .expect("edit prepares");
    assert!(prepared.url.ends_with("/images/edits"));
    assert!(sent(&prepared).get("mask").is_none());
}

#[test]
fn native_edit_forwards_string_and_object_masks() {
    for extra in [
        format!(r#","mask":"{MASK}""#),
        format!(r#","mask":{{"image_url":"{MASK}"}}"#),
    ] {
        let prepared = prepare_openai_image(
            &config(),
            ClientShape::ImageEdit,
            "gpt-image-2.5-sunburst",
            &body(&extra),
        )
        .expect("masked edit prepares");
        let mask = sent(&prepared)
            .get("mask")
            .and_then(|mask| mask.get("image_url"))
            .and_then(Json::as_str)
            .map(str::to_string);
        assert_eq!(mask.as_deref(), Some(MASK));
    }
}

#[test]
fn mask_requires_an_edit_and_an_image_url() {
    let generation = Json::parse(format!(r#"{{"prompt":"x","mask":"{MASK}"}}"#).as_bytes())
        .expect("generation body parses");
    let Err(error) = prepare_openai_image(
        &config(),
        ClientShape::ImageGeneration,
        "gpt-image-2.5-sunburst",
        &generation,
    ) else {
        panic!("generation must reject a mask");
    };
    assert!(error.contains("mask requires an image edit"), "{error}");
    let Err(error) = prepare_openai_image(
        &config(),
        ClientShape::ImageEdit,
        "gpt-image-2.5-sunburst",
        &body(r#","mask":{"file_id":"file-1"}"#),
    ) else {
        panic!("file_id masks must be rejected");
    };
    assert!(error.contains("image_url only"), "{error}");
}

#[test]
fn native_generation_preserves_api_key_and_image_options() {
    let mut config = config();
    config.auth_kind = "bearer".into();
    config.credential = object([("api_key", Json::string("test-key"))]);
    let request =
        Json::parse(br#"{"prompt":"draw a label","quality":"high","size":"1536x1024","n":2}"#)
            .expect("generation body parses");
    let prepared = prepare_openai_image(
        &config,
        ClientShape::ImageGeneration,
        "gpt-image-2",
        &request,
    )
    .expect("generation prepares");
    assert!(prepared.url.ends_with("/v1/images/generations"));
    assert!(
        prepared
            .headers
            .contains(&("Authorization".into(), "Bearer test-key".into()))
    );
    let body = sent(&prepared);
    assert_eq!(body.get("quality").and_then(Json::as_str), Some("high"));
    assert_eq!(body.get("size").and_then(Json::as_str), Some("1536x1024"));
    assert_eq!(body.get("n").and_then(Json::as_u64), Some(2));
}

#[test]
fn multipart_mask_file_becomes_the_mask_field() {
    let boundary = "mask-boundary";
    let mut raw = Vec::new();
    for (name, filename, data) in [
        ("prompt", None, b"fix the label".as_slice()),
        (
            "image",
            Some("source.png"),
            b"\x89PNG\r\n\x1a\nsource".as_slice(),
        ),
        (
            "mask",
            Some("mask.png"),
            b"\x89PNG\r\n\x1a\nmask".as_slice(),
        ),
    ] {
        raw.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        let disposition = match filename {
            Some(file) => format!(
                "Content-Disposition: form-data; name=\"{name}\"; filename=\"{file}\"\r\nContent-Type: image/png\r\n\r\n"
            ),
            None => format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n"),
        };
        raw.extend_from_slice(disposition.as_bytes());
        raw.extend_from_slice(data);
        raw.extend_from_slice(b"\r\n");
    }
    raw.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    let content_type = format!("multipart/form-data; boundary={boundary}");
    let parsed = prepare_media_multipart(&raw, &content_type, false).expect("multipart parses");
    let mask = parsed
        .get("mask")
        .and_then(Json::as_str)
        .unwrap_or_default();
    assert!(mask.starts_with("data:image/png;base64,"), "{mask}");
    assert_eq!(
        parsed
            .get("image_urls")
            .and_then(Json::as_array)
            .map(<[Json]>::len),
        Some(1)
    );
}
