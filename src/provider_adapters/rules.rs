use std::collections::{BTreeSet, HashMap};

use super::delimited::Filter as DelimitedFilter;
use super::paths::{Segment, parse as parse_path, visit_mut};
use crate::Json;

#[derive(Clone, Debug)]
pub(super) struct Scope {
    apis: Option<BTreeSet<String>>,
}

impl Scope {
    fn applies(&self, api: &str) -> bool {
        self.apis.as_ref().is_none_or(|apis| {
            apis.contains(api)
                || api
                    .strip_prefix("openai-")
                    .is_some_and(|legacy| apis.contains(legacy))
        })
    }
}

#[derive(Clone, Debug)]
pub(super) enum Rule {
    Rename {
        path: Vec<Segment>,
        from: String,
        to: String,
        scope: Scope,
    },
    Drop {
        path: Vec<Segment>,
        field: String,
        scope: Scope,
    },
    Set {
        path: Vec<Segment>,
        field: String,
        value: Json,
        scope: Scope,
    },
    Coalesce {
        path: Vec<Segment>,
        from: Vec<String>,
        to: String,
        scope: Scope,
    },
    Delimited {
        path: Vec<Segment>,
        field: String,
        open: String,
        close: String,
        target: Option<String>,
        scope: Scope,
    },
}

#[derive(Default)]
pub(super) struct StreamState {
    filters: HashMap<(usize, String), DelimitedFilter>,
}

pub(crate) struct ApplyResult {
    pub changed: bool,
    pub suppress: bool,
}

pub(super) fn compile(value: &Json) -> Result<Rule, String> {
    let op = value
        .get("op")
        .and_then(Json::as_str)
        .ok_or_else(|| "adapter rule op is required".to_string())?;
    let path_text = value
        .get("path")
        .and_then(Json::as_str)
        .ok_or_else(|| "adapter rule path is required".to_string())?;
    let path = parse_path(path_text)?;
    let scope = Scope {
        apis: value
            .get("apis")
            .and_then(Json::as_array)
            .map(|values| {
                values
                    .iter()
                    .map(|value| {
                        let api = value
                            .as_str()
                            .ok_or_else(|| "adapter rule APIs must be strings".to_string())?;
                        if api.is_empty()
                            || api.len() > 128
                            || !api.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
                            })
                        {
                            return Err("adapter API names must be bounded tokens".to_string());
                        }
                        Ok(api.to_string())
                    })
                    .collect::<Result<BTreeSet<_>, String>>()
            })
            .transpose()?,
    };
    let field = |name: &str| {
        value
            .get(name)
            .and_then(Json::as_str)
            .filter(|field| !field.is_empty() && field.len() <= 128)
            .map(str::to_string)
            .ok_or_else(|| format!("adapter rule {name} is required"))
    };
    match op {
        "rename_field" => Ok(Rule::Rename {
            path,
            from: field("from")?,
            to: field("to")?,
            scope,
        }),
        "drop_field" => Ok(Rule::Drop {
            path,
            field: field("field")?,
            scope,
        }),
        "set_field" => Ok(Rule::Set {
            path,
            field: field("field")?,
            value: value
                .get("value")
                .cloned()
                .ok_or_else(|| "adapter set_field value is required".to_string())?,
            scope,
        }),
        "coalesce_field" => {
            let from = value
                .get("from")
                .and_then(Json::as_array)
                .ok_or_else(|| "adapter coalesce_field from array is required".to_string())?
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .filter(|field| !field.is_empty() && field.len() <= 128)
                        .map(str::to_string)
                        .ok_or_else(|| "adapter coalesce fields must be strings".to_string())
                })
                .collect::<Result<Vec<_>, _>>()?;
            if from.is_empty() {
                return Err("adapter coalesce_field needs at least one source".to_string());
            }
            Ok(Rule::Coalesce {
                path,
                from,
                to: field("to")?,
                scope,
            })
        }
        "extract_delimited" => {
            let content_field = field("field")?;
            if path_text.rsplit('/').next() == Some(content_field.as_str()) {
                return Err(
                    "adapter extract_delimited path must select the owning object, not the field"
                        .to_string(),
                );
            }
            let open = field("open")?;
            let close = field("close")?;
            if open == close {
                return Err("adapter delimiters must differ".to_string());
            }
            Ok(Rule::Delimited {
                path,
                field: content_field,
                open,
                close,
                target: value
                    .get("target_field")
                    .and_then(Json::as_str)
                    .filter(|field| !field.is_empty() && field.len() <= 128)
                    .map(str::to_string),
                scope,
            })
        }
        _ => Err(format!("unknown adapter rule operation {op}")),
    }
}

pub(super) fn apply(rules: &[Rule], value: &mut Json, api: &str) -> bool {
    let mut changed = false;
    for rule in rules {
        if !scope(rule).applies(api) {
            continue;
        }
        let path = path(rule).to_vec();
        visit_mut(value, &path, "", &mut |target, _| {
            changed = apply_one(rule, target) || changed;
        });
    }
    changed
}

pub(super) fn apply_stream(
    rules: &[Rule],
    state: &mut StreamState,
    value: &mut Json,
    api: &str,
) -> ApplyResult {
    let mut changed = false;
    let mut suppressed_content = false;
    let mut emitted_content = false;
    for (index, rule) in rules.iter().enumerate() {
        if !scope(rule).applies(api) {
            continue;
        }
        let path = path(rule).to_vec();
        visit_mut(value, &path, "", &mut |target, key| {
            if let Rule::Delimited {
                field,
                open,
                close,
                target: destination,
                ..
            } = rule
            {
                let Some(Json::Object(object)) = Some(target) else {
                    return;
                };
                let Some(Json::String(text)) = object.get(field) else {
                    return;
                };
                let filter = state
                    .filters
                    .entry((index, key.to_string()))
                    .or_insert_with(|| DelimitedFilter::new(open, close));
                let (visible, extracted) = filter.push(text);
                if visible.is_empty() {
                    object.remove(field);
                    suppressed_content = true;
                } else {
                    object.insert(field.clone(), Json::string(visible));
                    emitted_content = true;
                }
                if let Some(destination) = destination
                    && !extracted.is_empty()
                {
                    append_string(object, destination, &extracted);
                    emitted_content = true;
                }
                changed = true;
            } else {
                changed = apply_one(rule, target) || changed;
            }
        });
    }
    ApplyResult {
        changed,
        suppress: suppressed_content && !emitted_content && !has_terminal_or_tool_payload(value),
    }
}

fn append_string(object: &mut std::collections::BTreeMap<String, Json>, field: &str, text: &str) {
    match object.get_mut(field) {
        Some(Json::String(current)) => current.push_str(text),
        _ => {
            object.insert(field.to_string(), Json::string(text));
        }
    }
}

fn apply_one(rule: &Rule, target: &mut Json) -> bool {
    let Json::Object(object) = target else {
        return false;
    };
    match rule {
        Rule::Rename { from, to, .. } => {
            if object.contains_key(to) {
                return false;
            }
            object
                .remove(from)
                .map(|value| object.insert(to.clone(), value))
                .is_some()
        }
        Rule::Drop { field, .. } => object.remove(field).is_some(),
        Rule::Set { field, value, .. } => {
            object.insert(field.clone(), value.clone());
            true
        }
        Rule::Coalesce { from, to, .. } => {
            if object.get(to).is_some_and(|value| value != &Json::Null) {
                return false;
            }
            let value = from.iter().find_map(|field| object.get(field).cloned());
            if let Some(value) = value {
                object.insert(to.clone(), value);
                true
            } else {
                false
            }
        }
        Rule::Delimited {
            field,
            open,
            close,
            target,
            ..
        } => {
            let Some(Json::String(text)) = object.get(field) else {
                return false;
            };
            let mut filter = DelimitedFilter::new(open, close);
            let (mut visible, extracted) = filter.push(text);
            let (tail, tail_extracted) = filter.finish();
            visible.push_str(&tail);
            object.insert(field.clone(), Json::string(visible));
            if let Some(target) = target {
                append_string(object, target, &(extracted + &tail_extracted));
            }
            true
        }
    }
}

fn has_terminal_or_tool_payload(value: &Json) -> bool {
    value
        .get("choices")
        .and_then(Json::as_array)
        .and_then(|choices| choices.first())
        .is_some_and(|choice| {
            choice
                .get("finish_reason")
                .is_some_and(|reason| reason != &Json::Null)
                || choice
                    .get("delta")
                    .and_then(Json::as_object)
                    .is_some_and(|delta| {
                        delta.keys().any(|key| {
                            !matches!(
                                key.as_str(),
                                "role" | "content" | "reasoning" | "reasoning_content"
                            )
                        })
                    })
        })
}

fn scope(rule: &Rule) -> &Scope {
    match rule {
        Rule::Rename { scope, .. }
        | Rule::Drop { scope, .. }
        | Rule::Set { scope, .. }
        | Rule::Coalesce { scope, .. }
        | Rule::Delimited { scope, .. } => scope,
    }
}

fn path(rule: &Rule) -> &[Segment] {
    match rule {
        Rule::Rename { path, .. }
        | Rule::Drop { path, .. }
        | Rule::Set { path, .. }
        | Rule::Coalesce { path, .. }
        | Rule::Delimited { path, .. } => path,
    }
}
