//! Exact public multipart contract for Ideogram V4.5 edits.
use crate::*;

#[cfg(test)]
mod tests;

pub(crate) const IDEOGRAM_EDIT_MODEL: &str = "ideogram/v4.5/edit";
pub(crate) const IDEOGRAM_QUALITIES: &[&str] = &["very_low", "low", "medium", "high"];
pub(crate) const IDEOGRAM_MAX_IMAGES: u64 = 8;
pub(crate) const IDEOGRAM_MAX_INPUTS: usize = 5;
pub(crate) const IDEOGRAM_MIN_DIMENSION: u64 = 256;
pub(crate) const IDEOGRAM_SIZE_STEP: u64 = 32;
pub(crate) const IDEOGRAM_MAX_AREA: u64 = 4_194_304;
pub(crate) const IDEOGRAM_MAX_RATIO: u64 = 6;
/// A mask takes one of the reference slots: primary plus three references.
pub(crate) const IDEOGRAM_MAX_MASKED_INPUTS: usize = 4;
pub(crate) const IDEOGRAM_MASK_SEMANTICS: &str = "black = edit, white = keep; same width and height as the first image, with both regions; at most three references; size auto; edit_precision high is Precise Edit, which restores unchanged pixels";

/// Fal bills regular Ideogram 4.5 edits per image by quality, whatever the size
/// (https://fal.ai/models/ideogram/v4.5/edit, read 2026-10-28). Precise Edit
/// (`edit_precision=high`) has no published price.
const IDEOGRAM_REGULAR_EDIT_USD: &[(&str, f64)] = &[
    ("very_low", 0.008),
    ("low", 0.03),
    ("medium", 0.06),
    ("high", 0.22),
];

/// Charge for one client edit request, or `None` when no price is published.
pub(crate) fn ideogram_edit_charge(body: &Json) -> Option<f64> {
    let precision = body
        .get("edit_precision")
        .and_then(Json::as_str)
        .unwrap_or("regular");
    if precision != "regular" {
        return None;
    }
    let quality = body
        .get("quality")
        .and_then(Json::as_str)
        .unwrap_or("medium");
    let images = body
        .get("n")
        .or_else(|| body.get("num_images"))
        .and_then(Json::as_u64)
        .unwrap_or(1);
    let unit = IDEOGRAM_REGULAR_EDIT_USD
        .iter()
        .find(|(name, _)| *name == quality)?
        .1;
    Some(round_usd(unit * images as f64))
}

/// `Some(charge)` on the fal Ideogram edit route, whose token prices are zero
/// because fal bills per image; `None` for every other route. The body is only
/// read for that route.
pub(crate) fn ideogram_route_charge(
    upstream_model: &str,
    provider_kind: &str,
    body: impl FnOnce() -> Option<Json>,
) -> Option<Option<f64>> {
    (provider_kind == "fal" && upstream_model == IDEOGRAM_EDIT_MODEL)
        .then(|| body().as_ref().and_then(ideogram_edit_charge))
}

/// Per-image charge for the route an attempt used, read from the fal request it
/// sent (multipart client bodies are not JSON). Zero token prices there would
/// otherwise read as a known $0 charge: price the request or leave it unknown.
pub(crate) fn candidate_image_charge(
    candidate: &Candidate,
    prepared: &PreparedRequest,
) -> Option<Option<f64>> {
    let kind = candidate
        .provider
        .config
        .read()
        .expect("provider config lock")
        .kind
        .clone();
    let model = &candidate.deployment.config.upstream_model;
    seedream_route_charge(model, &kind, || Json::parse(&prepared.body).ok())
        .or_else(|| ideogram_route_charge(model, &kind, || Json::parse(&prepared.body).ok()))
        .or_else(|| flux3_route_charge(model, &kind))
}

pub(crate) fn ideogram_image_edit(body: &Json) -> Result<Json, String> {
    let input = body
        .as_object()
        .ok_or("image edit body must be an object")?;
    for key in input.keys() {
        if !matches!(
            key.as_str(),
            "model"
                | "prompt"
                | "image_urls"
                | "n"
                | "quality"
                | "size"
                | "seed"
                | "response_format"
                | "edit_precision"
                | "sync_mode"
                | "image_size"
                | "num_images"
                | "mask"
        ) {
            return Err(format!("Ideogram edit does not support parameter {key}"));
        }
    }
    let prompt = body
        .get("prompt")
        .and_then(Json::as_str)
        .filter(|p| !p.trim().is_empty() && p.chars().count() <= 10_000)
        .ok_or("Ideogram prompt must contain 1 to 10000 characters")?;
    let urls = body
        .get("image_urls")
        .and_then(Json::as_array)
        .filter(|urls| (1..=IDEOGRAM_MAX_INPUTS).contains(&urls.len()))
        .ok_or("Ideogram requires one primary image and at most four references")?;
    let urls = urls
        .iter()
        .map(|url| {
            media_url_value(url.as_str().ok_or("image_urls entries must be strings")?)
                .map(Json::string)
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mask = ideogram_mask(body)?;
    if mask.is_some() && urls.len() > IDEOGRAM_MAX_MASKED_INPUTS {
        return Err(
            "Ideogram masked edits accept one primary image and at most three references".into(),
        );
    }
    let mut fields = BTreeMap::new();
    fields.insert("prompt".into(), Json::string(prompt));
    fields.insert("image_url".into(), urls[0].clone());
    if let Some(mask) = mask {
        fields.insert("mask_url".into(), Json::string(mask));
    }
    if urls.len() > 1 {
        fields.insert(
            "reference_image_urls".into(),
            Json::Array(urls[1..].to_vec()),
        );
    }
    let precision = body
        .get("edit_precision")
        .map(|value| {
            value
                .as_str()
                .ok_or("Ideogram edit_precision must be a string")
        })
        .transpose()?
        .unwrap_or("regular");
    if !matches!(precision, "regular" | "high") {
        return Err("Ideogram edit_precision must be regular or high".into());
    }
    fields.insert("edit_precision".into(), Json::string(precision));
    if body.get("n").is_some() && body.get("num_images").is_some() {
        return Err("Ideogram n and num_images conflict".into());
    }
    if let Some(n) = body.get("n").or_else(|| body.get("num_images")) {
        let n = n
            .as_u64()
            .filter(|n| (1..=IDEOGRAM_MAX_IMAGES).contains(n))
            .ok_or("Ideogram n must be an integer between 1 and 8")?;
        fields.insert("num_images".into(), Json::number(n));
    }
    if let Some(quality) = body.get("quality") {
        let quality = quality
            .as_str()
            .filter(|q| IDEOGRAM_QUALITIES.contains(q))
            .ok_or("Ideogram quality must be very_low, low, medium, or high")?;
        fields.insert("quality".into(), Json::string(quality));
    }
    if body.get("size").is_some() && body.get("image_size").is_some() {
        return Err("Ideogram size and image_size conflict".into());
    }
    if let Some(size) = body.get("size").or_else(|| body.get("image_size")) {
        if precision == "high" && size.as_str() != Some("auto") {
            return Err("Ideogram high precision requires size auto".into());
        }
        if fields.contains_key("mask_url") && size.as_str() != Some("auto") {
            return Err("Ideogram masked edits require size auto".into());
        }
        let size = if let Some(size) = size.as_str() {
            ideogram_size(size)?
        } else {
            let width = size
                .get("width")
                .and_then(Json::as_u64)
                .ok_or("Ideogram image_size width must be an integer")?;
            let height = size
                .get("height")
                .and_then(Json::as_u64)
                .ok_or("Ideogram image_size height must be an integer")?;
            if size.as_object().is_none_or(|fields| fields.len() != 2) {
                return Err("Ideogram image_size supports only width and height".into());
            }
            ideogram_size(&format!("{width}x{height}"))?
        };
        fields.insert("image_size".into(), size);
    }
    if let Some(sync) = body.get("sync_mode") {
        fields.insert(
            "sync_mode".into(),
            Json::Bool(sync.as_bool().ok_or("Ideogram sync_mode must be boolean")?),
        );
    }
    if let Some(seed) = body.get("seed") {
        let Json::Number(value) = seed else {
            return Err("Ideogram seed must be an integer".into());
        };
        if value.parse::<i64>().is_err() {
            return Err("Ideogram seed must be a signed 64-bit integer".into());
        }
        fields.insert("seed".into(), seed.clone());
    }
    if let Some(format) = body.get("response_format")
        && !matches!(format.as_str(), Some("url" | "b64_json"))
    {
        return Err("Ideogram response_format must be url or b64_json".into());
    }
    Ok(Json::Object(fields))
}

/// The mask as a string URL or OpenAI's `{"image_url": ...}` object, sent as fal `mask_url`.
fn ideogram_mask(body: &Json) -> Result<Option<String>, String> {
    let Some(value) = body.get("mask") else {
        return Ok(None);
    };
    let url = match value.as_object() {
        Some(fields) if fields.len() == 1 => fields.get("image_url").and_then(Json::as_str),
        Some(_) => None,
        None => value.as_str(),
    }
    .ok_or("Ideogram mask must be an image URL, data URL or {\"image_url\": ...}")?;
    media_url_value(url).map(Some)
}

fn ideogram_size(size: &str) -> Result<Json, String> {
    if matches!(
        size,
        "auto"
            | "square"
            | "square_hd"
            | "portrait_4_3"
            | "landscape_4_3"
            | "portrait_16_9"
            | "landscape_16_9"
    ) {
        return Ok(Json::string(size));
    }
    let dimensions = size
        .split_once('x')
        .and_then(|(w, h)| Some((w.parse::<u64>().ok()?, h.parse::<u64>().ok()?)));
    let (width, height) = dimensions.ok_or("Ideogram size must be auto or WIDTHxHEIGHT")?;
    if width < IDEOGRAM_MIN_DIMENSION
        || height < IDEOGRAM_MIN_DIMENSION
        || width % IDEOGRAM_SIZE_STEP != 0
        || height % IDEOGRAM_SIZE_STEP != 0
        || width
            .checked_mul(height)
            .is_none_or(|area| area > IDEOGRAM_MAX_AREA)
        || width.max(height) / width.min(height) > IDEOGRAM_MAX_RATIO
        || width.max(height) > width.min(height) * IDEOGRAM_MAX_RATIO
    {
        return Err(
            "Ideogram dimensions must be >=256, multiples of 32, area <=4194304, ratio <=6:1"
                .into(),
        );
    }
    Ok(object([
        ("width", Json::number(width)),
        ("height", Json::number(height)),
    ]))
}

/// Catalog metadata comes from the same constants as request validation.
pub(crate) fn ideogram_catalog_fields() -> Vec<(&'static str, Json)> {
    vec![
        (
            "supported_qualities",
            Json::Array(
                IDEOGRAM_QUALITIES
                    .iter()
                    .map(|q| Json::string(*q))
                    .collect(),
            ),
        ),
        (
            "supported_parameters",
            Json::Array(
                [
                    "prompt",
                    "image",
                    "n",
                    "quality",
                    "size",
                    "seed",
                    "response_format",
                    "edit_precision",
                    "sync_mode",
                    "image_size",
                    "num_images",
                    "mask",
                ]
                .into_iter()
                .map(Json::string)
                .collect(),
            ),
        ),
        ("masks", Json::Bool(true)),
        ("mask_semantics", Json::string(IDEOGRAM_MASK_SEMANTICS)),
        (
            "supported_response_formats",
            Json::Array(["url", "b64_json"].into_iter().map(Json::string).collect()),
        ),
        (
            "image_constraints",
            object([
                ("max_input_images", Json::number(IDEOGRAM_MAX_INPUTS)),
                (
                    "n",
                    object([
                        ("min", Json::number(1)),
                        ("max", Json::number(IDEOGRAM_MAX_IMAGES)),
                    ]),
                ),
                (
                    "size",
                    object([
                        ("format", Json::string("auto or WIDTHxHEIGHT")),
                        ("min_dimension", Json::number(IDEOGRAM_MIN_DIMENSION)),
                        ("dimension_multiple", Json::number(IDEOGRAM_SIZE_STEP)),
                        ("max_area", Json::number(IDEOGRAM_MAX_AREA)),
                        ("max_aspect_ratio", Json::number(IDEOGRAM_MAX_RATIO)),
                    ]),
                ),
                (
                    "seed",
                    object([
                        ("type", Json::string("integer")),
                        ("min", Json::number(i64::MIN)),
                        ("max", Json::number(i64::MAX)),
                    ]),
                ),
                (
                    "edit_precision",
                    Json::Array(["regular", "high"].into_iter().map(Json::string).collect()),
                ),
            ]),
        ),
    ]
}
