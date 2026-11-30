//! Preserve an OpenAI JSON schema on the native Anthropic output contract.
use crate::*;

pub(super) fn apply_format(body: &Json, wire: &mut BTreeMap<String, Json>) -> Result<(), String> {
    let Some(format) = body
        .get("response_format")
        .filter(|value| !matches!(value, Json::Null))
    else {
        return Ok(());
    };
    let kind = format
        .get("type")
        .and_then(Json::as_str)
        .ok_or("response_format requires type")?;
    // Existing text and prompt-directed JSON-object requests carry no schema.
    if matches!(kind, "text" | "json_object") {
        return Ok(());
    }
    if kind != "json_schema" {
        return Err(format!("unsupported response_format type {kind}"));
    }
    let specification = format
        .get("json_schema")
        .and_then(Json::as_object)
        .ok_or("response_format.json_schema must be an object")?;
    let schema = specification
        .get("schema")
        .filter(|value| value.as_object().is_some())
        .ok_or("response_format.json_schema.schema must be an object")?;
    let native = object([
        ("type", Json::string("json_schema")),
        ("schema", schema.clone()),
    ]);
    let output = wire
        .entry("output_config".into())
        .or_insert_with(|| Json::Object(Json::object()));
    let Json::Object(fields) = output else {
        return Err("output_config must be an object".into());
    };
    if fields
        .get("format")
        .is_some_and(|previous| previous != &native)
    {
        return Err("response_format conflicts with output_config.format".into());
    }
    // Keep the schema byte-for-value. Unsupported provider constraints must
    // fail explicitly, never disappear in a compatibility transformation.
    fields.insert("format".into(), native);
    Ok(())
}
