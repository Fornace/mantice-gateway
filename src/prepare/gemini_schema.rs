//! JSON Schema to Gemini `Schema`.
//!
//! Gemini's `Schema` is a fixed subset of OpenAPI 3.0, and its proto parser
//! rejects every field name outside that subset with HTTP 400 INVALID_ARGUMENT
//! -- for the whole request, not the offending tool. A client that declares a
//! literal with `const`, reuses a definition through `$ref`, or spells a
//! nullable field as `"type": ["string", "null"]` therefore loses the entire
//! turn. Translate what has an exact Gemini equivalent, drop what does not.
use crate::*;

#[cfg(test)]
mod tests;

/// Deeper than any hand-written tool schema; a guard, not a budget.
const MAX_DEPTH: usize = 64;

/// `$ref` is inlined at every site it appears, so a `$defs` chain whose levels
/// each name the next one twice doubles per level: a two-kilobyte declaration
/// can otherwise emit megabytes of schema into the upstream body. Bound the
/// output, not just its depth. No honest tool schema comes close.
const MAX_NODES: usize = 10_000;

pub(super) fn gemini_schema(schema: &Json) -> Json {
    Conversion {
        root: schema,
        active: Vec::new(),
        budget: MAX_NODES,
    }
    .convert(schema, 0)
}

struct Conversion<'a> {
    root: &'a Json,
    /// The `$ref` pointers currently being inlined; a cycle stops at its second
    /// visit.
    active: Vec<String>,
    budget: usize,
}

impl Conversion<'_> {
    fn convert(&mut self, schema: &Json, depth: usize) -> Json {
        let empty = || Json::Object(Json::object());
        // A boolean schema constrains nothing Gemini can express.
        let Json::Object(fields) = schema else {
            return empty();
        };
        if depth >= MAX_DEPTH || self.budget == 0 {
            return empty();
        }
        self.budget -= 1;
        let mut output = Json::object();
        if let Some(pointer) = fields.get("$ref").and_then(Json::as_str) {
            self.inline_reference(pointer, depth, &mut output);
        }
        for (key, value) in fields {
            match key.as_str() {
                "type" => declare_type(value, &mut output),
                "const" => declare_const(value, fields, &mut output),
                "enum" => declare_enum(value, &mut output),
                "properties" => {
                    if let Json::Object(properties) = value {
                        let converted = properties
                            .iter()
                            .map(|(name, schema)| (name.clone(), self.convert(schema, depth + 1)))
                            .collect();
                        output.insert(key.clone(), Json::Object(converted));
                    }
                }
                "items" => {
                    // Draft-04 tuple form: Gemini's `items` holds one schema.
                    let items = match value {
                        Json::Array(values) => values.first(),
                        other => Some(other),
                    };
                    if let Some(items) = items {
                        output.insert(key.clone(), self.convert(items, depth + 1));
                    }
                }
                // `oneOf` is `anyOf` plus an exclusivity Gemini cannot state.
                "anyOf" | "oneOf" => {
                    if let Json::Array(variants) = value {
                        // TypeBox and other JSON Schema clients encode a nullable T as
                        // anyOf(T, null). Gemini validates the type on the property
                        // itself. Retain T's complete schema there, including limits.
                        if let [a, b] = variants.as_slice() {
                            let nullable_value = if is_null_schema(a) {
                                Some(b)
                            } else if is_null_schema(b) {
                                Some(a)
                            } else {
                                None
                            };
                            if let Some(value) = nullable_value {
                                merge(&mut output, self.convert(value, depth + 1));
                                output.insert("nullable".into(), Json::Bool(true));
                                continue;
                            }
                        }
                        let converted = variants
                            .iter()
                            .map(|variant| self.convert(variant, depth + 1))
                            .collect();
                        output.insert("anyOf".to_string(), Json::Array(converted));
                    }
                }
                "allOf" => {
                    if let Json::Array(parts) = value {
                        for part in parts {
                            let converted = self.convert(part, depth + 1);
                            merge(&mut output, converted);
                        }
                    }
                }
                _ if gemini_field(key, value) => {
                    output.insert(key.clone(), value.clone());
                }
                _ => {}
            }
        }
        Json::Object(output)
    }

    /// Gemini has no `$ref`, and no `$defs` to point one at. Inline the target
    /// so the shared definition survives the translation.
    fn inline_reference(
        &mut self,
        pointer: &str,
        depth: usize,
        output: &mut BTreeMap<String, Json>,
    ) {
        if self.active.iter().any(|seen| seen == pointer) {
            return;
        }
        let Some(target) = resolve(self.root, pointer) else {
            return;
        };
        self.active.push(pointer.to_string());
        let converted = self.convert(target, depth + 1);
        self.active.pop();
        merge(output, converted);
    }
}

fn is_null_schema(schema: &Json) -> bool {
    schema.get("type").and_then(Json::as_str) == Some("null")
}

fn resolve<'a>(root: &'a Json, pointer: &str) -> Option<&'a Json> {
    // Only same-document pointers are resolvable: a schema registry Gemini
    // cannot fetch is the same as no schema at all.
    let path = pointer.strip_prefix("#/")?;
    let mut current = root;
    for token in path.split('/') {
        let token = token.replace("~1", "/").replace("~0", "~");
        current = match current {
            Json::Object(fields) => fields.get(&token)?,
            Json::Array(values) => values.get(token.parse::<usize>().ok()?)?,
            _ => return None,
        };
    }
    Some(current)
}

/// Own fields win over anything inlined from `$ref` or merged from `allOf`.
fn merge(target: &mut BTreeMap<String, Json>, source: Json) {
    let Json::Object(source) = source else {
        return;
    };
    for (key, value) in source {
        match target.get_mut(&key) {
            Some(Json::Object(existing)) if key == "properties" => {
                let Json::Object(value) = value else { continue };
                for (name, schema) in value {
                    existing.entry(name).or_insert(schema);
                }
            }
            Some(Json::Array(existing)) if key == "required" => {
                let Json::Array(value) = value else { continue };
                for name in value {
                    if !existing.contains(&name) {
                        existing.push(name);
                    }
                }
            }
            Some(_) => {}
            None => {
                target.insert(key, value);
            }
        }
    }
}

fn declare_type(value: &Json, output: &mut BTreeMap<String, Json>) {
    // `["string", "null"]` is JSON Schema's nullable; Gemini has a flag.
    let names = match value {
        Json::String(_) => std::slice::from_ref(value),
        Json::Array(names) => names.as_slice(),
        _ => return,
    };
    if names.iter().any(|name| name.as_str() == Some("null")) {
        output.insert("nullable".to_string(), Json::Bool(true));
    }
    let named = names
        .iter()
        .find(|name| name.as_str().is_some_and(|name| name != "null"));
    if let Some(name) = named {
        output.insert("type".to_string(), name.clone());
    }
}

/// A single-value `enum` is the same constraint as `const`, and Gemini's enum
/// is a repeated string: a non-string literal survives only as its type.
fn declare_const(
    value: &Json,
    fields: &BTreeMap<String, Json>,
    output: &mut BTreeMap<String, Json>,
) {
    let inferred = match value {
        Json::String(literal) => {
            let single = Json::Array(vec![Json::string(literal.clone())]);
            output.insert("enum".to_string(), single);
            "string"
        }
        Json::Number(_) => "number",
        Json::Bool(_) => "boolean",
        Json::Array(_) => "array",
        Json::Object(_) => "object",
        Json::Null => return,
    };
    if !fields.contains_key("type") {
        output.insert("type".to_string(), Json::string(inferred));
    }
}

/// Gemini rejects a non-string enum value outright. Dropping the constraint
/// keeps the field; a wrongly typed one would lose the request.
fn declare_enum(value: &Json, output: &mut BTreeMap<String, Json>) {
    if string_array(value) {
        output.insert("enum".to_string(), value.clone());
    }
}

/// The fields Gemini's `Schema` defines with no translation, and the shape it
/// accepts for each. Everything else -- `$schema`, `additionalProperties`,
/// `exclusiveMinimum`, `multipleOf`, `if`/`then`/`else`, `patternProperties`,
/// `uniqueItems`, `examples`, `readOnly` -- is dropped.
fn gemini_field(key: &str, value: &Json) -> bool {
    match key {
        "description" | "title" | "format" | "pattern" => matches!(value, Json::String(_)),
        "minimum" | "maximum" => matches!(value, Json::Number(_)),
        "minLength" | "maxLength" | "minItems" | "maxItems" | "minProperties" | "maxProperties" => {
            value.as_u64().is_some()
        }
        "nullable" => matches!(value, Json::Bool(_)),
        "required" | "propertyOrdering" => string_array(value),
        "default" | "example" => true,
        _ => false,
    }
}

fn string_array(value: &Json) -> bool {
    value
        .as_array()
        .is_some_and(|values| values.iter().all(|value| value.as_str().is_some()))
}
