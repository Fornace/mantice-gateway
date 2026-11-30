//! Resolve gateway aspect/tier conveniences into documented OpenAI size strings.
use super::{contract::*, string};
use crate::*;

pub(super) fn resolve(body: &Json, arbitrary: bool) -> Result<Option<String>, String> {
    let aspect = string(body, "aspect")?.map(ratio).transpose()?;
    let aspect_ratio = string(body, "aspect_ratio")?.map(ratio).transpose()?;
    if let (Some(a), Some(b)) = (aspect, aspect_ratio)
        && a.0 * b.1 != b.0 * a.1
    {
        return Err("aspect and aspect_ratio conflict".into());
    }
    let aspect = aspect_ratio.or(aspect);
    let requested = string(body, "size")?;
    if requested.is_none() && aspect.is_none() {
        return Ok(None);
    }
    let size = requested.unwrap_or("1K");
    if size == "auto" && aspect.is_none() {
        return Ok(Some(size.into()));
    }
    let tier = match size {
        "auto" | "1K" => Some(1024),
        "2K" => Some(2048),
        "4K" => Some(MAX_EDGE),
        _ => None,
    };
    let (width, height) = if let Some(edge) = tier {
        let (rw, rh) = aspect.unwrap_or((1, 1));
        if !arbitrary {
            if edge != 1024 {
                return Err("this OpenAI image model supports only the 1K size tier".into());
            }
            match (rw, rh) {
                (w, h) if w == h => (1024, 1024),
                (w, h) if w * 2 == h * 3 => (1536, 1024),
                (w, h) if w * 3 == h * 2 => (1024, 1536),
                _ => {
                    return Err(
                        "this OpenAI image model supports aspect ratios 1:1, 3:2 and 2:3 only"
                            .into(),
                    );
                }
            }
        } else {
            tier_dimensions(edge, rw, rh)
        }
    } else {
        let (width, height) = dimensions(size)?;
        if let Some((rw, rh)) = aspect {
            // Custom dimensions are never rounded or clamped.
            if width * rh != height * rw {
                return Err("size dimensions conflict with aspect_ratio".into());
            }
        }
        (width, height)
    };
    let mapped = format!("{width}x{height}");
    if !arbitrary && !STANDARD_SIZES.contains(&mapped.as_str()) {
        return Err(
            "this OpenAI image model supports auto, 1024x1024, 1536x1024 and 1024x1536 sizes only"
                .into(),
        );
    }
    validate_dimensions(width, height)?;
    Ok(Some(mapped))
}

fn ratio(value: &str) -> Result<(u64, u64), String> {
    let (width, height) = value.split_once(':').ok_or("aspect_ratio must be W:H")?;
    let width = positive(width)?;
    let height = positive(height)?;
    if width > height * MAX_RATIO || height > width * MAX_RATIO {
        return Err("OpenAI image aspect_ratio must be between 1:3 and 3:1".into());
    }
    Ok((width, height))
}

fn positive(value: &str) -> Result<u64, String> {
    let number = if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        value
            .parse::<u64>()
            .map_err(|_| "invalid image dimension or ratio")?
    } else {
        return Err("image dimensions and aspect ratios require positive integers".into());
    };
    if number == 0 || number > u32::MAX as u64 {
        return Err("image dimension or ratio is out of range".into());
    }
    Ok(number)
}

fn dimensions(value: &str) -> Result<(u64, u64), String> {
    let (width, height) = value
        .split_once('x')
        .ok_or("size must be auto, 1K, 2K, 4K or WIDTHxHEIGHT")?;
    Ok((positive(width)?, positive(height)?))
}

fn tier_dimensions(edge: u64, rw: u64, rh: u64) -> (u64, u64) {
    let ratio = rw.max(rh) as f64 / rw.min(rh) as f64;
    let edge = (edge as f64)
        .max((MIN_PIXELS as f64 * ratio).sqrt())
        .min((MAX_PIXELS as f64 * ratio).sqrt())
        .min(MAX_EDGE as f64);
    let long = ((edge / SIZE_MULTIPLE as f64).floor() as u64) * SIZE_MULTIPLE;
    let mut short = ((edge / ratio / SIZE_MULTIPLE as f64).round() as u64) * SIZE_MULTIPLE;
    while long * short > MAX_PIXELS {
        short -= SIZE_MULTIPLE;
    }
    while long * short < MIN_PIXELS {
        short += SIZE_MULTIPLE;
    }
    if rw >= rh {
        (long, short)
    } else {
        (short, long)
    }
}

fn validate_dimensions(width: u64, height: u64) -> Result<(), String> {
    if width > MAX_EDGE
        || height > MAX_EDGE
        || width % SIZE_MULTIPLE != 0
        || height % SIZE_MULTIPLE != 0
    {
        return Err(format!(
            "OpenAI image size edges must be multiples of {SIZE_MULTIPLE} and at most {MAX_EDGE}"
        ));
    }
    if width > height * MAX_RATIO || height > width * MAX_RATIO {
        return Err("OpenAI image size aspect ratio must be between 1:3 and 3:1".into());
    }
    if !(MIN_PIXELS..=MAX_PIXELS).contains(&(width * height)) {
        return Err(format!(
            "OpenAI image size must have {MIN_PIXELS}..={MAX_PIXELS} pixels"
        ));
    }
    Ok(())
}
