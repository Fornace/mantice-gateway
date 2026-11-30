use super::*;

pub(super) fn append(body: &Json, out: &mut Vec<(&str, Json)>) -> Result<(), String> {
    if let Some(tools) = body.get("tools") {
        let tools = tools.as_array().ok_or("Anthropic tools must be an array")?;
        let mut converted = Vec::new();
        for tool in tools {
            if tool
                .get("type")
                .is_some_and(|value| value.as_str() != Some("custom"))
            {
                note("Skipped unsupported Anthropic hosted tools");
                continue;
            }
            let name = content::required(tool, "name")?;
            let schema = tool
                .get("input_schema")
                .filter(|value| matches!(value, Json::Object(_)))
                .ok_or("Anthropic tool requires object input_schema")?;
            let mut function = vec![("name", Json::string(name)), ("parameters", schema.clone())];
            for key in ["description", "strict"] {
                if let Some(value) = tool.get(key) {
                    function.push((key, value.clone()));
                }
            }
            converted.push(object([
                ("type", Json::string("function")),
                ("function", object(function)),
            ]));
        }
        out.push(("tools", Json::Array(converted)));
    }
    if let Some(choice) = body.get("tool_choice") {
        if !out.iter().any(|(key, value)| {
            *key == "tools" && value.as_array().is_some_and(|tools| !tools.is_empty())
        }) {
            note("Skipped Anthropic tool choice because no supported tools remain");
            return Ok(());
        }
        if choice.get("disable_parallel_tool_use") == Some(&Json::Bool(true)) {
            note("Skipped unsupported Anthropic parallel tool restriction");
        }
        let converted = match choice.get("type").and_then(Json::as_str) {
            Some(kind @ ("auto" | "none")) => Json::string(kind),
            Some("any") => Json::string("required"),
            Some("tool") => object([
                ("type", Json::string("function")),
                (
                    "function",
                    object([("name", Json::string(content::required(choice, "name")?))]),
                ),
            ]),
            _ => {
                note("Skipped unsupported Anthropic tool choice");
                return Ok(());
            }
        };
        out.push(("tool_choice", converted));
    }
    Ok(())
}
