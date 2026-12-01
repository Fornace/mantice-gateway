use super::*;

pub(super) const MANIFEST_LIMIT: usize = 2 * 1024 * 1024;
const SHAPES: &[&str] = &[
    "openai_chat",
    "openai_responses",
    "anthropic_messages",
    "openai_images",
    "openai_images_edit",
];

pub(super) fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value.get(key).and_then(Json::as_str).unwrap_or_default()
}

pub(super) fn items<'a>(value: &'a Json, key: &str) -> &'a [Json] {
    value.get(key).and_then(Json::as_array).unwrap_or_default()
}

pub(super) fn valid_id(id: &str) -> bool {
    let lead = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    id.len() <= 64
        && id.bytes().next().is_some_and(lead)
        && id.bytes().all(|b| lead(b) || b == b'-' || b == b'_')
}

pub(super) fn id(value: &str) -> Result<&str, String> {
    valid_id(value)
        .then_some(value)
        .ok_or_else(|| "invalid plugin or repository ID".into())
}

pub(super) fn http_url(url: &str) -> Result<&str, String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    let authority = rest
        .unwrap_or_default()
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || url.contains(['\\', '#'])
        || url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err("expected an HTTP(S) URL without user info or fragment".into());
    }
    Ok(url)
}

pub(super) fn endpoint(url: &str) -> Result<&str, String> {
    if url.contains('?') {
        return Err("plugin endpoint must not contain a query".into());
    }
    Ok(http_url(url)?.trim_end_matches('/'))
}

pub(super) fn absolute_manifest_url(url: &str) -> Result<String, String> {
    let url = http_url(url.trim())?;
    let (path, query) = url.split_once('?').unwrap_or((url, ""));
    if path.ends_with(".json") {
        return Ok(url.into());
    }
    let mut result = format!("{}/mantice-repo.json", path.trim_end_matches('/'));
    if !query.is_empty() {
        result.push('?');
        result.push_str(query);
    }
    Ok(result)
}

fn string_field(value: &Json, key: &str, required: bool) -> Result<(), String> {
    match value.get(key) {
        Some(Json::String(text)) if !required || !text.trim().is_empty() => Ok(()),
        None if !required => Ok(()),
        _ => Err(format!("invalid manifest field {key}")),
    }
}

fn array<'a>(value: &'a Json, key: &str) -> Result<&'a [Json], String> {
    value
        .get(key)
        .and_then(Json::as_array)
        .ok_or_else(|| format!("{key} must be an array"))
}

pub(super) fn digest(value: &str) -> Result<&str, String> {
    (value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then_some(value)
        .ok_or_else(|| "binary requires an exact SHA-256 digest".into())
}

pub(super) fn validate_manifest(value: &Json, repository_entry: bool) -> Result<(), String> {
    id(text(value, "id"))?;
    for key in ["name", "version"] {
        string_field(value, key, true)?;
    }
    for key in ["description", "icon"] {
        string_field(value, key, false)?;
    }
    if !repository_entry && value.get("protocolVersion").and_then(Json::as_u64) != Some(1) {
        return Err("plugin server protocolVersion must be 1".into());
    }
    if value.get("capabilities").is_some()
        && array(value, "capabilities")?
            .iter()
            .any(|item| item.as_str().is_none())
    {
        return Err("capabilities must contain strings".into());
    }
    let mut seen = BTreeSet::new();
    for kind in array(value, "providerTypes")? {
        let kind_id = id(text(kind, "id"))?;
        if !seen.insert(kind_id) {
            return Err("duplicate provider type".into());
        }
        string_field(kind, "name", false)?;
        string_field(kind, "baseUrl", false)?;
        if array(kind, "supportsShapes")?
            .iter()
            .any(|shape| !shape.as_str().is_some_and(|s| SHAPES.contains(&s)))
        {
            return Err("invalid provider shape".into());
        }
        if kind.get("authMode").is_some()
            && !matches!(
                text(kind, "authMode"),
                "none" | "credential" | "interactive"
            )
        {
            return Err("invalid provider authMode".into());
        }
    }
    if repository_entry {
        let runtime = value
            .get("runtime")
            .filter(|v| v.as_object().is_some())
            .ok_or("runtime must be an object")?;
        if let Some(binaries) = runtime.get("binaries") {
            for binary in binaries
                .as_object()
                .ok_or("binaries must be an object")?
                .values()
            {
                http_url(text(binary, "url"))?;
                digest(text(binary, "sha256"))?;
                string_field(binary, "entry", false)?;
            }
        }
        if runtime.get("remoteUrl").is_some() {
            endpoint(text(runtime, "remoteUrl"))?;
        }
        if let Some(oci) = runtime.get("oci") {
            string_field(oci, "image", true)?;
        }
    }
    Ok(())
}

pub(super) struct Repository {
    pub url: String,
    pub manifest: Json,
    pub fetched_at: u64,
}

impl Repository {
    pub fn json(&self) -> Json {
        let mut fields = self.manifest.as_object().cloned().unwrap_or_default();
        fields.insert("url".into(), Json::string(&self.url));
        fields.insert("fetchedAt".into(), Json::number(self.fetched_at));
        Json::Object(fields)
    }
}

pub(super) fn fetch(url: &str, limits: UpstreamHttpLimits) -> Result<Repository, String> {
    let url = absolute_manifest_url(url)?;
    let manifest = client::download_json(&url, limits)?;
    if manifest.get("schemaVersion").and_then(Json::as_u64) != Some(1) {
        return Err("repository schemaVersion must be 1".into());
    }
    id(text(&manifest, "id"))?;
    string_field(&manifest, "name", true)?;
    string_field(&manifest, "description", false)?;
    string_field(&manifest, "homepage", false)?;
    let mut seen = BTreeSet::new();
    for entry in array(&manifest, "plugins")? {
        validate_manifest(entry, true)?;
        if !seen.insert(text(entry, "id")) {
            return Err("duplicate repository plugin ID".into());
        }
    }
    Ok(Repository {
        url,
        manifest,
        fetched_at: unix_seconds(),
    })
}
