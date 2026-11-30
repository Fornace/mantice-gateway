//! MiniMax H3 uses the existing video edge with a provider-native or caller-defaulted body.
use crate::*;

pub(crate) const H3_MAX_MODEL: &str = "MiniMax-H3-Max";
/// MiniMax serves 2K only from its quality variant, so a 2K request on an H3 Max route runs there.
const H3_MODEL: &str = "MiniMax-H3";
const H3_RATIOS: [&str; 7] = ["adaptive", "21:9", "16:9", "4:3", "1:1", "3:4", "9:16"];
const T2V_RATIOS: [&str; 6] = ["21:9", "16:9", "4:3", "1:1", "3:4", "9:16"];
const EXPANSION_MODES: [&str; 3] = ["disabled", "balanced", "quality"];
const RESOLUTION_ERROR: &str =
    "MiniMax H3 video supports resolution 480P, 768P or 2K (default 768P; 2K runs on MiniMax-H3)";

struct H3Variant {
    model: &'static str,
    resolutions: &'static [&'static str],
    durations: std::ops::RangeInclusive<u64>,
}

const H3_MAX: H3Variant = H3Variant {
    model: H3_MAX_MODEL,
    resolutions: &["480P", "768P"],
    durations: 5..=15,
};
const H3: H3Variant = H3Variant {
    model: H3_MODEL,
    resolutions: &["480P", "768P", "2K"],
    durations: 4..=15,
};

pub(super) fn prepare(
    config: &ProviderConfig,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let mut output = body.clone();
    let Json::Object(fields) = &mut output else {
        return Err("video request body must be an object".into());
    };
    let model =
        if model == H3_MAX_MODEL && fields.get("resolution").and_then(Json::as_str) == Some("2K") {
            H3_MODEL
        } else {
            model
        };
    fields.insert("model".into(), Json::string(model));
    if fields
        .remove("enable_safety_checker")
        .is_some_and(|value| value != Json::Bool(true))
    {
        return Err("MiniMax moderation cannot be disabled".into());
    }
    for unsupported in ["quality", "size", "with_audio", "seed"] {
        if fields.contains_key(unsupported) {
            return Err(format!(
                "MiniMax video does not declare the {unsupported} option"
            ));
        }
    }
    if let Some(prompt) = fields.remove("prompt") {
        if fields.contains_key("content") {
            return Err("supply MiniMax content or a prompt, not both".into());
        }
        let text = prompt
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .ok_or_else(|| "video prompt must be a non-empty string".to_string())?;
        fields.insert(
            "content".into(),
            Json::Array(vec![object([
                ("type", Json::string("text")),
                ("text", Json::string(text)),
            ])]),
        );
    }
    for alias in ["aspect_ratio", "aspectRatio"] {
        if let Some(ratio) = fields.remove(alias) {
            if fields.get("ratio").is_some_and(|native| native != &ratio) {
                return Err("conflicting MiniMax ratio options".into());
            }
            fields.insert("ratio".into(), ratio);
        }
    }
    let expansion = fields.remove("prompt_expansion_mode");
    if fields.contains_key("promptExpansionMode") {
        return Err("use prompt_expansion_mode or extra.prompt_expansion_mode".into());
    }
    if model == H3_MAX_MODEL {
        apply_h3_settings(fields, &H3_MAX)?;
        insert_expansion_mode(fields, expansion)?;
    } else if model == H3_MODEL {
        // MiniMax rejects `extra` for this model, so prompt expansion cannot be chosen.
        if expansion.is_some() || fields.contains_key("extra") {
            return Err(
                "MiniMax-H3 (2K) accepts no prompt_expansion_mode or other extra options".into(),
            );
        }
        apply_h3_settings(fields, &H3)?;
    } else if expansion.is_some() {
        insert_expansion_mode(fields, expansion)?;
    }
    let mut headers = vec![("Content-Type".into(), "application/json".into())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: format!(
            "{}/v2/video_generation",
            resolved_provider_base_url(config)?
        ),
        method: "POST".into(),
        headers,
        body: output.encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "minimax-video".into(),
        adapter: None,
    })
}

fn apply_h3_settings(
    fields: &mut BTreeMap<String, Json>,
    variant: &H3Variant,
) -> Result<(), String> {
    let name = variant.model;
    let items = fields
        .get("content")
        .and_then(Json::as_array)
        .filter(|items| !items.is_empty())
        .ok_or_else(|| format!("{name} requires a non-empty content array or prompt"))?;
    let mut has_text = false;
    let mut text_only = true;
    for item in items {
        match item.get("type").and_then(Json::as_str) {
            Some("text") => {
                if item
                    .get("text")
                    .and_then(Json::as_str)
                    .is_some_and(|text| !text.trim().is_empty())
                {
                    has_text = true;
                }
            }
            Some("image_url" | "video_url" | "audio_url") => text_only = false,
            _ => {
                return Err(format!(
                    "{name} content items must declare text, image_url, video_url, or audio_url"
                ));
            }
        }
    }
    if !has_text {
        return Err(format!("{name} requires a non-empty text prompt"));
    }
    let resolution = fields
        .entry("resolution".into())
        .or_insert_with(|| Json::string("768P"))
        .as_str()
        .ok_or_else(|| format!("{name} resolution must be a string"))?;
    if !variant.resolutions.contains(&resolution) {
        return Err(RESOLUTION_ERROR.into());
    }
    let (first, last) = (variant.durations.start(), variant.durations.end());
    let duration_error =
        || format!("{name} duration must be an integer from {first} through {last} seconds");
    let duration = fields
        .entry("duration".into())
        .or_insert_with(|| Json::number(5))
        .as_u64()
        .ok_or_else(duration_error)?;
    if !variant.durations.contains(&duration) {
        return Err(duration_error());
    }
    let default_ratio = if text_only { "16:9" } else { "adaptive" };
    let ratio = fields
        .entry("ratio".into())
        .or_insert_with(|| Json::string(default_ratio))
        .as_str()
        .ok_or_else(|| format!("{name} ratio must be a string"))?;
    let allowed_ratios = if text_only {
        &T2V_RATIOS[..]
    } else {
        &H3_RATIOS[..]
    };
    if !allowed_ratios.contains(&ratio) {
        return Err(if text_only {
            format!("{name} text-to-video ratio must be 21:9, 16:9, 4:3, 1:1, 3:4, or 9:16")
        } else {
            format!("{name} ratio must be adaptive, 21:9, 16:9, 4:3, 1:1, 3:4, or 9:16")
        });
    }
    Ok(())
}

fn insert_expansion_mode(
    fields: &mut BTreeMap<String, Json>,
    mode: Option<Json>,
) -> Result<(), String> {
    let extra = fields
        .entry("extra".into())
        .or_insert_with(|| Json::Object(BTreeMap::new()));
    let Json::Object(extra_fields) = extra else {
        return Err("MiniMax extra options must be an object".into());
    };
    for key in extra_fields.keys() {
        if key != "prompt_expansion_mode" {
            return Err("MiniMax-H3-Max extra supports only prompt_expansion_mode".into());
        }
    }
    if let Some(mode) = &mode
        && extra_fields
            .get("prompt_expansion_mode")
            .is_some_and(|native| native != mode)
    {
        return Err("conflicting MiniMax prompt expansion options".into());
    }
    let mode = extra_fields
        .entry("prompt_expansion_mode".into())
        .or_insert_with(|| mode.unwrap_or_else(|| Json::string("balanced")))
        .as_str()
        .ok_or_else(|| {
            "prompt_expansion_mode must be disabled, balanced, or quality".to_string()
        })?;
    if !EXPANSION_MODES.contains(&mode) {
        return Err("prompt_expansion_mode must be disabled, balanced, or quality".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
