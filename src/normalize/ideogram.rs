//! fal image edit output delivery on the existing HTTP transport (Ideogram,
//! Seedream). Download errors are terminal after generation, with recoverable
//! URLs.
use crate::*;

pub(crate) fn fal_image_edit_delivery(
    response: CurlResponse,
    b64: bool,
    upstream_model: &str,
) -> HttpResponse {
    let result = match Json::parse(&response.body) {
        Ok(result) => result,
        Err(error) => {
            return image_delivery_terminal("invalid upstream JSON", &error, &response, &[]);
        }
    };
    let urls: Vec<&str> = result
        .get("images")
        .and_then(Json::as_array)
        .into_iter()
        .flatten()
        .filter_map(|image| image.get("url").and_then(Json::as_str))
        .collect();
    let valid_urls = result
        .get("images")
        .and_then(Json::as_array)
        .is_some_and(|images| !images.is_empty() && images.len() == urls.len());
    if !valid_urls {
        return image_delivery_terminal(
            "invalid_image_result",
            "fal image edit result requires nonempty images with URLs",
            &response,
            &urls,
        );
    }
    if !b64 {
        let data = result
            .get("images")
            .and_then(Json::as_array)
            .expect("validated images")
            .to_vec();
        return image_response(&result, response.status, data, upstream_model);
    }
    let mut data = Vec::with_capacity(urls.len());
    let images = result
        .get("images")
        .and_then(Json::as_array)
        .expect("validated images");
    for (image, url) in images.iter().zip(&urls) {
        let inline = match inline_image(url) {
            Ok(inline) => inline,
            Err(error) => {
                return image_delivery_terminal("invalid inline image", &error, &response, &urls);
            }
        };
        if let Some((mime, encoded)) = inline {
            let mut fields = image.as_object().expect("validated image").clone();
            fields.remove("url");
            fields.insert("b64_json".into(), Json::string(encoded));
            fields.insert("content_type".into(), Json::string(mime));
            data.push(Json::Object(fields));
            continue;
        }
        match download_image(url) {
            Ok((bytes, mime)) => {
                let mut fields = image.as_object().expect("validated image").clone();
                fields.remove("url");
                if let Some((width, height)) = super::image_size::dimensions(&bytes) {
                    fields.insert("width".into(), Json::number(width));
                    fields.insert("height".into(), Json::number(height));
                }
                fields.insert("b64_json".into(), Json::string(base64_encode(&bytes)));
                fields.insert("content_type".into(), Json::string(mime));
                data.push(Json::Object(fields));
            }
            Err(error) => {
                return image_delivery_terminal("image download failed", &error, &response, &urls);
            }
        }
    }
    image_response(&result, response.status, data, upstream_model)
}

fn image_response(
    result: &Json,
    status: u16,
    data: Vec<Json>,
    upstream_model: &str,
) -> HttpResponse {
    let mut fields = result.as_object().expect("validated result").clone();
    fields.remove("images");
    // Native output identity: which upstream model actually produced it.
    fields.insert("model".into(), Json::string(upstream_model));
    // Fal may downscale auto-size edits to its area limit; report what came back.
    if let Some(size) = data.first().and_then(|image| {
        let w = image.get("width")?.as_u64()?;
        let h = image.get("height")?.as_u64()?;
        Some(format!("{w}x{h}"))
    }) {
        fields.insert("size".into(), Json::string(size));
    }
    fields.insert("created".into(), Json::number(unix_seconds()));
    fields.insert("data".into(), Json::Array(data));
    HttpResponse::json(status, Json::Object(fields))
}

fn inline_image(url: &str) -> Result<Option<(&str, &str)>, String> {
    let Some(value) = url.strip_prefix("data:") else {
        return Ok(None);
    };
    let (mime, encoded) = value
        .split_once(";base64,")
        .ok_or("invalid inline image URL")?;
    if !matches!(mime, "image/png" | "image/jpeg" | "image/webp")
        || encoded.is_empty()
        || encoded.len() % 4 != 0
        || encoded
            .bytes()
            .any(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'+' | b'/' | b'='))
    {
        return Err("inline image must contain PNG, JPEG or WebP base64".into());
    }
    Ok(Some((mime, encoded)))
}

fn download_image(url: &str) -> Result<(Vec<u8>, &'static str), String> {
    let host = url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .ok_or("fal output download requires an HTTPS URL")?;
    if host != "fal.media" && !host.ends_with(".fal.media") {
        return Err("fal output download requires a fal.media host".into());
    }
    // No bearer credentials, redirects, retry, or resubmission. Preserve bytes.
    let response = curl_request(
        "GET",
        url,
        &[],
        &[],
        120_000,
        10_000,
        UpstreamHttpLimits::default(),
    )
    .map_err(|error| error.to_string())?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "image GET HTTP {}; exact body prefix base64: {}",
            response.status,
            base64_encode(&response.body[..response.body.len().min(64 * 1024)])
        ));
    }
    image_bytes(response.body, &response.content_type)
}

/// Admit media from actual signatures and response MIME, without decoding.
fn image_bytes(bytes: Vec<u8>, declared: &str) -> Result<(Vec<u8>, &'static str), String> {
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(b"\xff\xd8\xff") && bytes.ends_with(b"\xff\xd9") {
        "image/jpeg"
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        "image/webp"
    } else {
        return Err(format!(
            "download is not PNG, JPEG, or WebP; MIME {declared}; exact prefix base64: {}",
            base64_encode(&bytes[..bytes.len().min(64 * 1024)])
        ));
    };
    let declared = declared.split(';').next().unwrap_or("").trim();
    if !matches!(declared, "" | "application/octet-stream") && declared != mime {
        return Err(format!(
            "download MIME {declared} disagrees with encoded {mime}"
        ));
    }
    Ok((bytes, mime))
}

pub(crate) fn image_delivery_terminal(
    code: &str,
    message: &str,
    response: &CurlResponse,
    urls: &[&str],
) -> HttpResponse {
    let mut delivered = HttpResponse::json(
        422,
        object([(
            "error",
            object([
                ("type", Json::string("image_delivery_error")),
                ("code", Json::string(code)),
                ("message", Json::string(message)),
                ("retryable", Json::Bool(false)),
                ("provider_http_status", Json::number(response.status)),
                (
                    "provider_body_base64",
                    Json::string(base64_encode(
                        &response.body[..response.body.len().min(64 * 1024)],
                    )),
                ),
                ("provider_body_bytes", Json::number(response.body.len())),
                (
                    "provider_body_sha256",
                    Json::string(sha256_hex(&response.body)),
                ),
                (
                    "output_urls",
                    Json::Array(urls.iter().map(|url| Json::string(*url)).collect()),
                ),
            ]),
        )]),
    );
    delivered
        .headers
        .push(("x-should-retry".into(), "false".into()));
    delivered
}
