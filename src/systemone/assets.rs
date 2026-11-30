//! Validate asset references and upload envelopes without altering image bytes.
//! Image decoding, pixel dimensions and processed/expanded limits belong upstream.
use super::*;
use crate::multipart::MultipartPart;

const MAX_IMAGE_BYTES: usize = 16 * 1024 * 1024;

pub(super) fn validate(value: &Json, parts: Option<&[MultipartPart]>) -> Result<(), String> {
    let Some(assets) = value.get("assets") else {
        if parts.is_some_and(|parts| parts.len() > 1) {
            return Err("multipart image parts require assets".into());
        }
        return Ok(());
    };
    let assets = assets
        .as_object()
        .filter(|assets| !assets.is_empty())
        .ok_or("assets must be a nonempty object keyed by image reference")?;
    let mut reference_bytes = 0_usize;
    let mut used_parts = BTreeSet::new();
    for (reference, asset) in assets {
        reference_bytes += reference.len();
        if reference.trim().is_empty() || reference.len() > 1024 || reference_bytes > 65_536 {
            return Err(
                "asset references must be nonempty, at most 1024 bytes each and 65536 bytes total"
                    .into(),
            );
        }
        if !referenced(value, reference) {
            return Err(format!(
                "asset {reference} is not referenced in state, instructions, or criteria"
            ));
        }
        let asset = asset
            .as_object()
            .ok_or_else(|| format!("asset {reference} must be an object"))?;
        if asset
            .get("type")
            .is_some_and(|kind| kind.as_str() != Some("image"))
        {
            return Err(format!("asset {reference} type must be image"));
        }
        if asset
            .get("format")
            .is_some_and(|format| !matches!(format.as_str(), Some("png" | "jpg" | "jpeg")))
        {
            return Err(format!(
                "asset {reference} format must be png, jpg, or jpeg"
            ));
        }
        // TypeSafe explicitly gives part precedence over data_base64.
        if let Some(part) = asset.get("part") {
            let part = part
                .as_str()
                .filter(|name| !name.is_empty() && *name != "request")
                .ok_or_else(|| format!("asset {reference} part must name an image part"))?;
            let parts = parts
                .ok_or_else(|| format!("asset {reference} part requires multipart/form-data"))?;
            let image = parts
                .iter()
                .skip(1)
                .find(|image| image.name == part)
                .ok_or_else(|| format!("asset {reference} refers to missing part {part}"))?;
            if !used_parts.insert(part) {
                return Err(format!(
                    "multipart image part {part} belongs to more than one asset"
                ));
            }
            if image.data.is_empty() || image.data.len() > MAX_IMAGE_BYTES {
                return Err(format!("image part {part} must contain 1..16 MiB"));
            }
            if image.content_type.as_deref().is_some_and(|kind| {
                !matches!(
                    kind,
                    "image/png" | "image/jpeg" | "image/jpg" | "application/octet-stream"
                )
            }) {
                return Err(format!("image part {part} must be PNG or JPEG"));
            }
        } else {
            if !asset.contains_key("format") {
                return Err(format!("asset {reference} data_base64 requires format"));
            }
            let data = asset
                .get("data_base64")
                .and_then(Json::as_str)
                .ok_or_else(|| format!("asset {reference} requires data_base64 or part"))?;
            if !valid_base64(data.as_bytes()) {
                return Err(format!(
                    "asset {reference} data_base64 must use padded standard base64 without whitespace or a data: prefix"
                ));
            }
        }
    }
    if let Some(parts) = parts {
        for image in parts.iter().skip(1) {
            if !used_parts.contains(image.name.as_str()) {
                return Err(format!("multipart image part {} has no asset", image.name));
            }
        }
    }
    Ok(())
}

fn referenced(value: &Json, reference: &str) -> bool {
    if value
        .get("state")
        .is_some_and(|state| contains(state, reference))
    {
        return true;
    }
    value
        .get("questions")
        .and_then(Json::as_object)
        .is_some_and(|questions| {
            questions.values().any(|question| {
                ["instructions", "criteria"].iter().any(|key| {
                    question
                        .get(key)
                        .is_some_and(|value| contains(value, reference))
                })
            })
        })
}

fn contains(value: &Json, reference: &str) -> bool {
    match value {
        Json::String(text) => text.contains(reference),
        Json::Object(fields) => fields.values().any(|value| contains(value, reference)),
        Json::Array(values) => values.iter().any(|value| contains(value, reference)),
        _ => false,
    }
}

fn digit(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn valid_base64(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() % 4 != 0 {
        return false;
    }
    let padding = bytes.iter().rev().take_while(|byte| **byte == b'=').count();
    if padding > 2
        || bytes[..bytes.len() - padding]
            .iter()
            .any(|byte| digit(*byte).is_none())
    {
        return false;
    }
    let decoded = bytes.len() / 4 * 3 - padding;
    if decoded == 0 || decoded > MAX_IMAGE_BYTES {
        return false;
    }
    let last = digit(bytes[bytes.len() - padding - 1]).expect("validated digit");
    (padding != 1 || last & 3 == 0) && (padding != 2 || last & 15 == 0)
}
