//! Anthropic requires object tool inputs and forbids root combinators.
use super::*;

pub(super) fn input_schema(name: &str, parameters: Option<&Json>) -> Result<Json, String> {
    let mut schema = match parameters {
        None | Some(Json::Null) => Json::object(),
        Some(Json::Object(fields)) => fields.clone(),
        Some(_) => return Err(format!("tool {name} parameters must be a JSON object")),
    };
    if schema
        .get("type")
        .is_some_and(|kind| kind.as_str() != Some("object"))
    {
        return Err(format!("tool {name} parameters root type must be object"));
    }
    schema.insert("type".into(), Json::string("object"));
    if ["anyOf", "oneOf", "allOf"]
        .iter()
        .any(|keyword| schema.contains_key(*keyword))
    {
        if has_reference(&Json::Object(schema.clone())) {
            return Err(format!(
                "tool {name} root combinators with schema references are unsupported"
            ));
        }
        // NOT(NOT(S)) validates exactly S. Keep the complete source schema
        // nested, including closed branches. Flattening unions would lose
        // per-branch required/additionalProperties rules. References are
        // rejected above because nesting changes root JSON Pointer targets.
        return Ok(object([
            ("type", Json::string("object")),
            ("not", object([("not", Json::Object(schema))])),
        ]));
    }
    Ok(Json::Object(schema))
}

fn has_reference(value: &Json) -> bool {
    match value {
        Json::Object(fields) => fields.contains_key("$ref") || fields.values().any(has_reference),
        Json::Array(values) => values.iter().any(has_reference),
        _ => false,
    }
}
