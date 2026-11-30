use std::collections::BTreeMap;

use crate::*;

#[derive(Clone, Debug)]
pub(super) struct Override {
    path: Option<String>,
    method: Option<String>,
    headers: BTreeMap<String, String>,
}

fn api_token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn safe_path(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 512
        && !value.contains("://")
        && !value.contains("..")
        && !value.contains('\\')
        && !value.chars().any(char::is_control)
}

fn safe_header_name(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && ![
            "authorization",
            "cookie",
            "token",
            "secret",
            "api-key",
            "api_key",
        ]
        .iter()
        .any(|blocked| lower.contains(blocked))
}

pub(super) fn compile(program: &Json) -> Result<BTreeMap<String, Override>, String> {
    let Some(entries) = program.get("transport").and_then(Json::as_object) else {
        return Ok(BTreeMap::new());
    };
    if entries.len() > 32 {
        return Err("adapter request.transport has too many API overrides".to_string());
    }
    entries
        .iter()
        .map(|(api, value)| {
            if !api_token(api) {
                return Err("adapter transport API names must be bounded tokens".to_string());
            }
            let path = value.get("path").and_then(Json::as_str).map(str::to_string);
            if path.as_deref().is_some_and(|path| !safe_path(path)) {
                return Err("adapter transport path must be a safe relative API path".to_string());
            }
            let method = value
                .get("method")
                .and_then(Json::as_str)
                .map(|method| method.to_ascii_uppercase());
            if method.as_deref().is_some_and(|method| {
                !matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE")
            }) {
                return Err("adapter transport method is unsupported".to_string());
            }
            let headers = value
                .get("headers")
                .and_then(Json::as_object)
                .map(|headers| {
                    headers
                        .iter()
                        .map(|(name, value)| {
                            let value = value
                                .as_str()
                                .filter(|value| {
                                    value.len() <= 1_024 && !value.chars().any(char::is_control)
                                })
                                .ok_or_else(|| {
                                    "adapter transport header values must be safe strings"
                                        .to_string()
                                })?;
                            if !safe_header_name(name) {
                                return Err("adapter transport cannot set this header".to_string());
                            }
                            Ok((name.clone(), value.to_string()))
                        })
                        .collect::<Result<BTreeMap<_, _>, String>>()
                })
                .transpose()?
                .unwrap_or_default();
            Ok((
                api.clone(),
                Override {
                    path,
                    method,
                    headers,
                },
            ))
        })
        .collect()
}

fn selected<'a>(overrides: &'a BTreeMap<String, Override>, api: &str) -> Option<&'a Override> {
    overrides.get(api).or_else(|| {
        api.strip_prefix("openai-")
            .and_then(|legacy| overrides.get(legacy))
    })
}

pub(super) fn apply(
    prepared: &mut PreparedRequest,
    config: &ProviderConfig,
    overrides: &BTreeMap<String, Override>,
    api: &str,
) -> Result<bool, String> {
    let Some(selected) = selected(overrides, api) else {
        return Ok(false);
    };
    let mut changed = false;
    if let Some(path) = &selected.path {
        prepared.url = format!(
            "{}{}",
            resolved_provider_base_url(config)?.trim_end_matches('/'),
            path
        );
        changed = true;
    }
    if let Some(method) = &selected.method {
        prepared.method.clone_from(method);
        changed = true;
    }
    for (name, value) in &selected.headers {
        prepared
            .headers
            .retain(|(current, _)| !current.eq_ignore_ascii_case(name));
        prepared.headers.push((name.clone(), value.clone()));
        changed = true;
    }
    Ok(changed)
}
