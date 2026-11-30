//! Exact public contract for Seedream 5.5 image edits on fal.
//!
//! Upstream schema: official fal catalog entry `bytedance/seedream/v5.5/edit`
//! (`Seedream5ProV55EditInput`, read 2026-11-13). The result carries
//! `images: [{url, ...}]`, normalized by the shared fal media path.
use crate::*;

pub(crate) const SEEDREAM_EDIT_MODEL: &str = "bytedance/seedream/v5.5/edit";
pub(crate) const SEEDREAM_MAX_INPUTS: usize = 10;
pub(crate) const SEEDREAM_MAX_IMAGES: u64 = 6;
/// Each generated edge is at most 14,142 px, total area between 921,600 and
/// 4,624,220 px, aspect ratio between 1:16 and 16:1.
pub(crate) const SEEDREAM_MAX_EDGE: u64 = 14_142;
pub(crate) const SEEDREAM_MIN_AREA: u64 = 921_600;
pub(crate) const SEEDREAM_MAX_AREA: u64 = 4_624_220;
pub(crate) const SEEDREAM_MAX_RATIO: u64 = 16;
pub(crate) const SEEDREAM_SIZE_PRESETS: &[&str] = &[
    "square_hd",
    "square",
    "portrait_4_3",
    "portrait_16_9",
    "landscape_4_3",
    "landscape_16_9",
    "auto_1K",
    "auto_1.5K",
    "auto_2K",
];

/// Official fal pricing metadata for `bytedance/seedream/v5.5/edit`
/// (model page, read 2026-11-13): every output image costs $0.03 at up to
/// 2,610,000 pixels and $0.0405 above, plus $0.012 per input reference per
/// output image.
const SEEDREAM_OUTPUT_USD_LOW: f64 = 0.03;
const SEEDREAM_OUTPUT_USD_HIGH: f64 = 0.0405;
const SEEDREAM_TIER_BOUNDARY_PIXELS: u64 = 2_610_000;
const SEEDREAM_INPUT_USD: f64 = 0.012;

/// Charge for one client edit request with explicit output dimensions, or
/// `None` when the pixel count is not determinable from the request (named
/// size preset or provider default), because the price tier depends on it.
pub(crate) fn seedream_edit_charge(body: &Json) -> Option<f64> {
    let inputs = body.get("image_urls")?.as_array()?.len();
    let outputs = body
        .get("num_images")
        .or_else(|| body.get("n"))
        .and_then(Json::as_u64)
        .unwrap_or(1);
    let width = body.get("image_size")?.get("width")?.as_u64()?;
    let height = body.get("image_size")?.get("height")?.as_u64()?;
    let per_output = if width * height <= SEEDREAM_TIER_BOUNDARY_PIXELS {
        SEEDREAM_OUTPUT_USD_LOW
    } else {
        SEEDREAM_OUTPUT_USD_HIGH
    };
    Some(round_usd(
        outputs as f64 * (per_output + SEEDREAM_INPUT_USD * inputs as f64),
    ))
}

/// `Some(charge)` on the fal Seedream edit route, whose token prices are zero
/// because fal bills per image; `None` for every other route. The body is only
/// read for that route.
pub(crate) fn seedream_route_charge(
    upstream_model: &str,
    provider_kind: &str,
    body: impl FnOnce() -> Option<Json>,
) -> Option<Option<f64>> {
    (provider_kind == "fal" && upstream_model == SEEDREAM_EDIT_MODEL)
        .then(|| body().as_ref().and_then(seedream_edit_charge))
}

/// Translate the canonical image-edit body into the fal Seedream request.
pub(crate) fn seedream_image_edit(body: &Json) -> Result<Json, String> {
    reject_image_fields(
        body,
        SEEDREAM_EDIT_MODEL,
        &[
            "image",
            "n",
            "num_images",
            "image_size",
            "size",
            "output_format",
            "background",
            "watermark",
            "sync_mode",
            "enable_safety_checker",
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
    if !(1..=SEEDREAM_MAX_INPUTS).contains(&urls.len()) {
        return Err(format!(
            "Seedream edit requires between 1 and {SEEDREAM_MAX_INPUTS} reference images; fal would keep only the last 10"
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
    if body.get("image_size").is_some() && body.get("size").is_some() {
        return Err("Seedream image_size and size conflict".into());
    }
    let image_size = match (body.get("image_size"), body.get("size")) {
        (Some(value), None) => value.clone(),
        (None, Some(value)) => {
            let size = value
                .as_str()
                .ok_or("Seedream size must be a WIDTHxHEIGHT string")?;
            if SEEDREAM_SIZE_PRESETS.contains(&size) {
                Json::string(size)
            } else {
                let (width, height) = size
                    .split_once('x')
                    .ok_or("Seedream size must be WIDTHxHEIGHT")?;
                let width = width
                    .parse::<u64>()
                    .map_err(|_| "invalid Seedream size width")?;
                let height = height
                    .parse::<u64>()
                    .map_err(|_| "invalid Seedream size height")?;
                object([
                    ("width", Json::number(width)),
                    ("height", Json::number(height)),
                ])
            }
        }
        _ => return finish_seedream_fields(body, fields),
    };
    insert_seedream_image_size(&mut fields, &image_size)?;
    finish_seedream_fields(body, fields)
}

/// Admit the remaining scalar options after prompt, images and size.
fn finish_seedream_fields(body: &Json, mut fields: BTreeMap<String, Json>) -> Result<Json, String> {
    if body.get("n").is_some() && body.get("num_images").is_some() {
        return Err("Seedream n and num_images conflict".into());
    }
    if let Some(number) = body.get("num_images").or_else(|| body.get("n")) {
        let number = number
            .as_u64()
            .ok_or("Seedream image count must be an integer")?;
        if !(1..=SEEDREAM_MAX_IMAGES).contains(&number) {
            return Err(format!(
                "Seedream num_images must be between 1 and {SEEDREAM_MAX_IMAGES}"
            ));
        }
        fields.insert("num_images".to_string(), Json::number(number));
    }
    if let Some(format) = body.get("output_format") {
        let format = format
            .as_str()
            .filter(|value| matches!(*value, "jpeg" | "png"))
            .ok_or("Seedream output_format must be jpeg or png")?;
        fields.insert("output_format".to_string(), Json::string(format));
    }
    if let Some(background) = body.get("background") {
        let background = background
            .as_str()
            .filter(|value| matches!(*value, "auto" | "opaque" | "transparent"))
            .ok_or("Seedream background must be auto, opaque or transparent")?;
        if background == "transparent"
            && body
                .get("output_format")
                .and_then(Json::as_str)
                .is_some_and(|format| format != "png")
        {
            return Err("Seedream transparent background requires output_format png".into());
        }
        fields.insert("background".to_string(), Json::string(background));
    }
    for key in ["watermark", "sync_mode", "enable_safety_checker"] {
        if let Some(value) = body.get(key) {
            fields.insert(
                key.to_string(),
                Json::Bool(
                    value
                        .as_bool()
                        .ok_or(format!("Seedream {key} must be boolean"))?,
                ),
            );
        }
    }
    match body.get("response_format").and_then(Json::as_str) {
        None | Some("url") | Some("b64_json") => {}
        Some(other) => {
            return Err(format!(
                "Seedream response_format must be url or b64_json, not {other}"
            ));
        }
    }
    Ok(Json::Object(fields))
}

/// Validate and place `image_size`: an explicit `{width, height}` object or a
/// documented preset string. Omitted size keeps the provider default
/// (`auto_2K`); the gateway never invents dimensions.
fn insert_seedream_image_size(
    fields: &mut BTreeMap<String, Json>,
    value: &Json,
) -> Result<(), String> {
    if let Some(preset) = value.as_str() {
        if !SEEDREAM_SIZE_PRESETS.contains(&preset) {
            return Err(format!(
                "Seedream image_size preset {preset} is not documented"
            ));
        }
        fields.insert("image_size".to_string(), Json::string(preset));
        return Ok(());
    }
    let size_object = value
        .as_object()
        .ok_or("Seedream image_size must be a preset or {width, height}")?;
    for key in size_object.keys() {
        if !matches!(key.as_str(), "width" | "height") {
            return Err(format!(
                "Seedream image_size does not support parameter {key}"
            ));
        }
    }
    let width = value
        .get("width")
        .and_then(Json::as_u64)
        .ok_or("Seedream image_size width must be a positive integer")?;
    let height = value
        .get("height")
        .and_then(Json::as_u64)
        .ok_or("Seedream image_size height must be a positive integer")?;
    if width > SEEDREAM_MAX_EDGE || height > SEEDREAM_MAX_EDGE {
        return Err(format!(
            "Seedream image_size edges must be at most {SEEDREAM_MAX_EDGE}"
        ));
    }
    let area = width * height;
    if !(SEEDREAM_MIN_AREA..=SEEDREAM_MAX_AREA).contains(&area) {
        return Err(format!(
            "Seedream image_size must have {SEEDREAM_MIN_AREA}..={SEEDREAM_MAX_AREA} pixels"
        ));
    }
    if width > height * SEEDREAM_MAX_RATIO || height > width * SEEDREAM_MAX_RATIO {
        return Err("Seedream image_size aspect ratio must be between 1:16 and 16:1".into());
    }
    fields.insert(
        "image_size".to_string(),
        object([
            ("width", Json::number(width)),
            ("height", Json::number(height)),
        ]),
    );
    Ok(())
}

/// Catalog row fields for a public group whose routes are all Seedream edit.
pub(crate) fn seedream_catalog_fields() -> Vec<(&'static str, Json)> {
    let presets = Json::Array(
        SEEDREAM_SIZE_PRESETS
            .iter()
            .map(|preset| Json::string(*preset))
            .collect(),
    );
    vec![
        (
            "supported_parameters",
            Json::Array(
                [
                    "prompt",
                    "image",
                    "image_size",
                    "size",
                    "n",
                    "num_images",
                    "output_format",
                    "background",
                    "watermark",
                    "sync_mode",
                    "enable_safety_checker",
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
                ("max_input_images", Json::number(SEEDREAM_MAX_INPUTS)),
                (
                    "n",
                    object([
                        ("min", Json::number(1)),
                        ("max", Json::number(SEEDREAM_MAX_IMAGES)),
                    ]),
                ),
                (
                    "size",
                    object([
                        (
                            "format",
                            Json::string("WIDTHxHEIGHT or image_size {width, height}"),
                        ),
                        ("presets", presets),
                        ("default", Json::string("auto_2K")),
                        ("max_edge", Json::number(SEEDREAM_MAX_EDGE)),
                        ("min_area", Json::number(SEEDREAM_MIN_AREA)),
                        ("max_area", Json::number(SEEDREAM_MAX_AREA)),
                        ("max_aspect_ratio", Json::number(SEEDREAM_MAX_RATIO)),
                    ]),
                ),
                (
                    "output_formats",
                    Json::Array(["jpeg", "png"].into_iter().map(Json::string).collect()),
                ),
                (
                    "backgrounds",
                    Json::Array(
                        ["auto", "opaque", "transparent"]
                            .into_iter()
                            .map(Json::string)
                            .collect(),
                    ),
                ),
            ]),
        ),
    ]
}
