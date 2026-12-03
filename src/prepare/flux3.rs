//! Exact public contract for Black Forest Labs FLUX 3 image edits on fal.
//!
//! Upstream schema: official fal catalog entry `blackforestlabs/flux-3/edit-image`
//! (`Flux3ImageEditInput`, read 2026-12-03). Output carries `images: [{url, ...}]`,
//! normalized by the shared fal image edit delivery path.
use crate::*;

pub(crate) const FLUX3_EDIT_MODEL: &str = "blackforestlabs/flux-3/edit-image";
pub(crate) const FLUX3_MAX_INPUTS: usize = 10;
pub(crate) const FLUX3_RESOLUTIONS: &[&str] = &["768sq", "1k", "1.5k", "2k", "4k"];
pub(crate) const FLUX3_ASPECT_RATIOS: &[&str] = &[
    "auto", "21:9", "2:1", "16:9", "3:2", "7:5", "4:3", "5:4", "1:1", "4:5", "3:4", "5:7", "2:3",
    "9:16", "1:2",
];

/// Return `Some(None)` on the fal FLUX 3 edit route so zero token prices do not
/// read as a known $0 charge when fal bills per output resolution tier.
pub(crate) fn flux3_route_charge(upstream_model: &str, provider_kind: &str) -> Option<Option<f64>> {
    (provider_kind == "fal" && upstream_model == FLUX3_EDIT_MODEL).then_some(None)
}

/// Translate the canonical image-edit body into the fal FLUX 3 Edit request.
pub(crate) fn flux3_image_edit(body: &Json) -> Result<Json, String> {
    reject_image_fields(
        body,
        FLUX3_EDIT_MODEL,
        &[
            "image",
            "resolution",
            "aspect_ratio",
            "output_format",
            "safety_tolerance",
            "enable_prompt_expansion",
            "sync_mode",
            "bounding_boxes",
            "version",
            "seed",
            "response_format",
        ],
    )?;
    let prompt = body
        .get("prompt")
        .and_then(Json::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "image edit prompt is required".to_string())?;
    let urls = body
        .get("image_urls")
        .and_then(Json::as_array)
        .ok_or_else(|| "image edit requires at least one image".to_string())?;
    if !(1..=FLUX3_MAX_INPUTS).contains(&urls.len()) {
        return Err(format!(
            "FLUX 3 edit requires between 1 and {FLUX3_MAX_INPUTS} reference images"
        ));
    }
    let mut fields = BTreeMap::new();
    fields.insert("prompt".to_string(), Json::string(prompt));
    let mut images = Vec::with_capacity(urls.len());
    for url in urls {
        let url = url
            .as_str()
            .ok_or_else(|| "image_urls entries must be strings".to_string())?;
        images.push(Json::string(media_url_value(url)?));
    }
    fields.insert("image_urls".to_string(), Json::Array(images));
    if let Some(resolution) = body.get("resolution") {
        let resolution = resolution
            .as_str()
            .filter(|v| FLUX3_RESOLUTIONS.contains(v))
            .ok_or("FLUX 3 resolution must be one of 768sq, 1k, 1.5k, 2k, 4k")?;
        fields.insert("resolution".to_string(), Json::string(resolution));
    }
    if let Some(ratio) = body.get("aspect_ratio") {
        let ratio = ratio
            .as_str()
            .filter(|v| FLUX3_ASPECT_RATIOS.contains(v))
            .ok_or("FLUX 3 aspect_ratio is not in the supported enum")?;
        fields.insert("aspect_ratio".to_string(), Json::string(ratio));
    }
    if let Some(format) = body.get("output_format") {
        let format = format
            .as_str()
            .filter(|v| matches!(*v, "jpeg" | "png"))
            .ok_or("FLUX 3 output_format must be jpeg or png")?;
        fields.insert("output_format".to_string(), Json::string(format));
    }
    if let Some(tol) = body.get("safety_tolerance") {
        let tol = tol
            .as_u64()
            .filter(|v| *v <= 4)
            .ok_or("FLUX 3 safety_tolerance must be an integer between 0 and 4")?;
        fields.insert("safety_tolerance".to_string(), Json::number(tol));
    }
    for key in ["enable_prompt_expansion", "sync_mode"] {
        if let Some(value) = body.get(key) {
            fields.insert(
                key.to_string(),
                Json::Bool(
                    value
                        .as_bool()
                        .ok_or(format!("FLUX 3 {key} must be boolean"))?,
                ),
            );
        }
    }
    if let Some(boxes) = body.get("bounding_boxes") {
        match boxes {
            Json::Null => {
                fields.insert("bounding_boxes".to_string(), Json::Null);
            }
            Json::Array(items) if items.len() <= 32 => {
                fields.insert("bounding_boxes".to_string(), Json::Array(items.clone()));
            }
            _ => {
                return Err(
                    "FLUX 3 bounding_boxes must be null or an array of at most 32 items".into(),
                );
            }
        }
    }
    if let Some(version) = body.get("version") {
        let version = version
            .as_str()
            .filter(|v| *v == "latest")
            .ok_or("FLUX 3 version must be latest")?;
        fields.insert("version".to_string(), Json::string(version));
    }
    if let Some(seed) = body.get("seed") {
        let Json::Number(value) = seed else {
            return Err("FLUX 3 seed must be an integer".into());
        };
        if value.parse::<i64>().is_err() {
            return Err("FLUX 3 seed must be a signed 64-bit integer".into());
        }
        fields.insert("seed".to_string(), seed.clone());
    }
    match body.get("response_format").and_then(Json::as_str) {
        None | Some("url") | Some("b64_json") => {}
        Some(other) => {
            return Err(format!(
                "FLUX 3 response_format must be url or b64_json, not {other}"
            ));
        }
    }
    Ok(Json::Object(fields))
}

/// Catalog row fields for a public group whose routes are all FLUX 3 edit.
pub(crate) fn flux3_catalog_fields() -> Vec<(&'static str, Json)> {
    vec![
        (
            "supported_parameters",
            Json::Array(
                [
                    "prompt",
                    "image",
                    "image_urls",
                    "resolution",
                    "aspect_ratio",
                    "output_format",
                    "safety_tolerance",
                    "enable_prompt_expansion",
                    "sync_mode",
                    "bounding_boxes",
                    "version",
                    "seed",
                    "response_format",
                ]
                .into_iter()
                .map(Json::string)
                .collect(),
            ),
        ),
        (
            "supported_response_formats",
            Json::Array(["url", "b64_json"].into_iter().map(Json::string).collect()),
        ),
        (
            "image_constraints",
            object([
                ("max_input_images", Json::number(FLUX3_MAX_INPUTS)),
                (
                    "resolutions",
                    Json::Array(FLUX3_RESOLUTIONS.iter().map(|v| Json::string(*v)).collect()),
                ),
                (
                    "aspect_ratios",
                    Json::Array(
                        FLUX3_ASPECT_RATIOS
                            .iter()
                            .map(|v| Json::string(*v))
                            .collect(),
                    ),
                ),
                (
                    "output_formats",
                    Json::Array(["jpeg", "png"].into_iter().map(Json::string).collect()),
                ),
                (
                    "safety_tolerance",
                    object([("min", Json::number(0)), ("max", Json::number(4))]),
                ),
            ]),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_flux3_edit_fields_and_rejects_invalid_values() {
        let body = object([
            ("prompt", Json::string("studio light tent packshot")),
            (
                "image_urls",
                Json::Array(vec![Json::string("https://example.com/a.jpg")]),
            ),
            ("resolution", Json::string("4k")),
            ("aspect_ratio", Json::string("3:2")),
            ("output_format", Json::string("jpeg")),
            ("safety_tolerance", Json::number(4)),
            ("seed", Json::number(42)),
            ("response_format", Json::string("url")),
        ]);
        let mapped = flux3_image_edit(&body).expect("valid flux3 body");
        assert_eq!(mapped.get("resolution"), Some(&Json::string("4k")));
        assert_eq!(mapped.get("aspect_ratio"), Some(&Json::string("3:2")));
        assert_eq!(mapped.get("safety_tolerance"), Some(&Json::number(4)));
        assert_eq!(mapped.get("seed"), Some(&Json::number(42)));
        assert!(mapped.get("response_format").is_none());

        let bad = object([
            ("prompt", Json::string("test")),
            (
                "image_urls",
                Json::Array(vec![Json::string("https://example.com/a.jpg")]),
            ),
            ("resolution", Json::string("8k")),
        ]);
        assert!(flux3_image_edit(&bad).is_err());
    }
}
