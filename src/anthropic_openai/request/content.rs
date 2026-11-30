use super::*;

pub(super) fn required<'a>(value: &'a Json, key: &str) -> Result<&'a str, String> {
    value
        .get(key)
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Anthropic {key} must be a nonempty string"))
}

pub(super) fn part(block: &Json, images: bool) -> Result<Option<Json>, String> {
    match block.get("type").and_then(Json::as_str) {
        Some("text") => {
            let text = block
                .get("text")
                .and_then(Json::as_str)
                .ok_or("Anthropic text block requires text")?;
            Ok(Some(object([
                ("type", Json::string("text")),
                ("text", Json::string(text)),
            ])))
        }
        Some("image") if images => match image(block) {
            Ok(image) => Ok(Some(image)),
            Err(error) if error.starts_with("unsupported") => {
                note("Skipped unsupported Anthropic image format");
                Ok(None)
            }
            Err(error) => Err(error),
        },
        Some("thinking") => {
            note("Converted Anthropic thinking to text without its signature");
            Ok(block
                .get("thinking")
                .and_then(Json::as_str)
                .map(|text| object([("type", Json::string("text")), ("text", Json::string(text))])))
        }
        Some("document") => {
            let text = block
                .get("source")
                .filter(|source| source.get("type").and_then(Json::as_str) == Some("text"))
                .and_then(|source| source.get("data"))
                .and_then(Json::as_str);
            note("Adapted or skipped unsupported Anthropic document fields");
            Ok(text
                .map(|text| object([("type", Json::string("text")), ("text", Json::string(text))])))
        }
        Some(_) => {
            note("Skipped unsupported Anthropic content blocks");
            Ok(None)
        }
        None => Err("Anthropic content block requires a supported type".into()),
    }
}

fn image(block: &Json) -> Result<Json, String> {
    let source = block
        .get("source")
        .ok_or("Anthropic image requires source")?;
    let url = match source.get("type").and_then(Json::as_str) {
        Some("url") => {
            let url = required(source, "url")?;
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return Err("Anthropic image URL must use http or https".into());
            }
            url.to_string()
        }
        Some("base64") => {
            let mime = required(source, "media_type")?;
            if !matches!(
                mime,
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            ) {
                return Err("unsupported Anthropic image media_type".into());
            }
            let data = required(source, "data")?;
            if data
                .bytes()
                .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, b'+' | b'/' | b'=')))
            {
                return Err("Anthropic image data must be base64".into());
            }
            format!("data:{mime};base64,{data}")
        }
        _ => return Err("unsupported Anthropic image source type".into()),
    };
    Ok(object([
        ("type", Json::string("image_url")),
        ("image_url", object([("url", Json::string(url))])),
    ]))
}

pub(super) fn content(value: &Json, images: bool) -> Result<Json, String> {
    match value {
        Json::String(_) => Ok(value.clone()),
        Json::Array(blocks) => Ok(Json::Array(
            blocks
                .iter()
                .filter_map(|block| part(block, images).transpose())
                .collect::<Result<_, _>>()?,
        )),
        _ => Err("Anthropic content must be text or an array of supported blocks".into()),
    }
}
