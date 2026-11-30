//! Aggregate indexed Chat choices without inventing completion or discarding output.
use super::*;

#[derive(Default)]
struct Choice {
    message: BTreeMap<String, Json>,
    logprobs: BTreeMap<String, Json>,
    tools: BTreeMap<u64, Tool>,
    legacy: Option<Tool>,
    finish: Option<String>,
}

#[derive(Default)]
struct Tool {
    id: Option<String>,
    kind: Option<String>,
    extensions: BTreeMap<String, Json>,
    function: BTreeMap<String, Json>,
}

pub(super) fn body(body: &[u8], model: &str, request: &[u8]) -> Result<Json, String> {
    let expected = Json::parse(request)
        .ok()
        .and_then(|v| v.get("n").and_then(Json::as_u64))
        .unwrap_or(1)
        .max(1);
    let mut id = None;
    let mut choices = BTreeMap::<u64, Choice>::new();
    let mut usage = None;
    for event in data_events(body) {
        stable_string(&event, "id", &mut id)?;
        if let Some(reported) = event.get("usage").filter(|v| **v != Json::Null) {
            if reported.as_object().is_none() {
                return Err("usage must be an object".into());
            }
            usage = Some(reported.clone());
        }
        let chunks = event
            .get("choices")
            .and_then(Json::as_array)
            .ok_or("Chat stream event must contain a choices array")?;
        for chunk in chunks {
            let index = chunk
                .get("index")
                .and_then(Json::as_u64)
                .ok_or("choice index is required")?;
            if index >= expected {
                extensions::warn("Provider returned more choices than requested; preserved them.");
            }
            let choice = choices.entry(index).or_default();
            let delta = chunk
                .get("delta")
                .and_then(Json::as_object)
                .ok_or("choice delta must be an object")?;
            if choice.finish.is_some() && !delta.is_empty() {
                return Err("choice emitted output after its terminal".into());
            }
            for (key, value) in delta {
                match key.as_str() {
                    "role" if value == &Json::Null || value.as_str() == Some("assistant") => {
                        continue;
                    }
                    "content" | "refusal" | "reasoning_content" | "reasoning" => {
                        if value == &Json::Null {
                            continue;
                        }
                        if value.as_str().is_none() {
                            return Err("Chat output delta must be a string or null".into());
                        }
                    }
                    "reasoning_details" | "annotations" => {
                        if value == &Json::Null {
                            continue;
                        }
                        let details = value
                            .as_array()
                            .ok_or("Chat detail delta must be an array")?;
                        if key == "reasoning_details"
                            && details.iter().any(|detail| detail.as_object().is_none())
                        {
                            return Err("reasoning_details entries must be objects".into());
                        }
                    }
                    "tool_calls" => {
                        if value == &Json::Null {
                            continue;
                        }
                        for call in value.as_array().ok_or("tool_calls must be an array")? {
                            let index = call
                                .get("index")
                                .and_then(Json::as_u64)
                                .ok_or("tool call index is required")?;
                            choice.tools.entry(index).or_default().push(call)?;
                        }
                        continue;
                    }
                    "function_call" => {
                        choice
                            .legacy
                            .get_or_insert_with(Tool::default)
                            .function(value)?;
                        continue;
                    }
                    _ => {}
                }
                extensions::merge(&mut choice.message, key, value);
            }
            if let Some(reason) = chunk.get("finish_reason").filter(|v| **v != Json::Null) {
                let reason = reason
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .ok_or("finish_reason must be a nonempty string or null")?;
                if !matches!(
                    reason,
                    "stop" | "length" | "tool_calls" | "content_filter" | "function_call"
                ) {
                    extensions::warn(
                        "Provider returned an unfamiliar finish reason; preserved it.",
                    );
                }
                if choice
                    .finish
                    .as_deref()
                    .is_some_and(|previous| previous != reason)
                {
                    return Err("conflicting choice terminal reasons".into());
                }
                choice.finish = Some(reason.to_string());
            }
            if let Some(logprobs) = chunk.get("logprobs").filter(|v| **v != Json::Null) {
                let fields = logprobs.as_object().ok_or("logprobs must be an object")?;
                for (key, value) in fields {
                    if matches!(key.as_str(), "content" | "refusal") {
                        if value == &Json::Null {
                            continue;
                        }
                        if value.as_array().is_none() {
                            return Err("logprobs tokens must be an array".into());
                        }
                    }
                    extensions::merge(&mut choice.logprobs, key, value);
                }
            }
        }
    }
    if choices.is_empty() {
        return Err("stream returned no choices".into());
    }
    if choices.len() as u64 != expected {
        extensions::warn(
            "Provider returned a different number of choices; kept the available choices.",
        );
    }
    let choices = choices
        .into_iter()
        .map(|(index, choice)| choice.finish(index))
        .collect::<Result<Vec<_>, _>>()?;
    let mut result = object([
        (
            "id",
            Json::string(id.unwrap_or_else(|| "chatcmpl_mantice_aggregated".into())),
        ),
        ("object", Json::string("chat.completion")),
        ("model", Json::string(model)),
        ("choices", Json::Array(choices)),
    ]);
    if let Some(usage) = usage {
        insert(&mut result, "usage".into(), usage);
    }
    Ok(result)
}

impl Choice {
    fn finish(self, index: u64) -> Result<Json, String> {
        let finish = self.finish.ok_or("choice ended without finish_reason")?;
        if finish == "tool_calls" && self.tools.is_empty() {
            return Err("tool_calls terminal has no tool calls".into());
        }
        if finish == "function_call" && self.legacy.is_none() {
            return Err("function_call terminal has no function call".into());
        }
        if !self.tools.is_empty() && self.legacy.is_some() {
            return Err("choice mixed tool_calls and legacy function_call".into());
        }
        if finish != "length"
            && self
                .legacy
                .as_ref()
                .is_some_and(|tool| !valid_function(&tool.function))
        {
            return Err("completed function_call is missing name or valid arguments".into());
        }
        let mut message = self.message;
        message
            .entry("role".into())
            .or_insert_with(|| Json::string("assistant"));
        message.entry("content".into()).or_insert(Json::Null);
        if !self.tools.is_empty() {
            let tools = self
                .tools
                .into_values()
                .map(|tool| tool.finish(&finish))
                .collect::<Result<Vec<_>, _>>()?;
            message.insert("tool_calls".into(), Json::Array(tools));
        }
        if let Some(legacy) = self.legacy {
            message.insert("function_call".into(), Json::Object(legacy.function));
        }
        let mut result = object([
            ("index", Json::number(index)),
            ("message", Json::Object(message)),
            ("finish_reason", Json::string(finish)),
        ]);
        if !self.logprobs.is_empty() {
            insert(&mut result, "logprobs".into(), Json::Object(self.logprobs));
        }
        Ok(result)
    }
}

impl Tool {
    fn push(&mut self, value: &Json) -> Result<(), String> {
        stable_string(value, "id", &mut self.id)?;
        stable_string(value, "type", &mut self.kind)?;
        let fields = value.as_object().ok_or("tool delta must be an object")?;
        for (key, value) in fields {
            if !matches!(key.as_str(), "index" | "id" | "type" | "function") {
                extensions::merge(&mut self.extensions, key, value);
            }
        }
        if let Some(function) = value.get("function") {
            self.function(function)?;
        }
        Ok(())
    }
    fn function(&mut self, value: &Json) -> Result<(), String> {
        let fields = value
            .as_object()
            .ok_or("function delta must be an object")?;
        for (key, value) in fields {
            if matches!(key.as_str(), "name" | "arguments") && value.as_str().is_none() {
                return Err("function name/arguments delta must be a string".into());
            }
            // Function names, like arguments, arrive in string fragments.
            if key == "name" {
                let previous = self
                    .function
                    .entry(key.clone())
                    .or_insert_with(|| Json::string(""));
                if let Json::String(previous) = previous {
                    previous.push_str(value.as_str().unwrap());
                }
            } else {
                extensions::merge(&mut self.function, key, value);
            }
        }
        Ok(())
    }
    fn finish(self, finish: &str) -> Result<Json, String> {
        let function = self.kind.as_deref().is_none_or(|kind| kind == "function");
        if finish != "length" && self.id.as_deref().unwrap_or("").is_empty() {
            return Err("completed tool call is missing id".into());
        }
        if function && finish != "length" && !valid_function(&self.function) {
            return Err("completed tool call is missing name or valid arguments".into());
        }
        let mut fields = self.extensions;
        fields.insert("id".into(), self.id.map(Json::string).unwrap_or(Json::Null));
        fields.insert(
            "type".into(),
            Json::string(self.kind.unwrap_or_else(|| "function".into())),
        );
        if function {
            fields.insert("function".into(), Json::Object(self.function));
        }
        Ok(Json::Object(fields))
    }
}

fn stable_string(value: &Json, key: &str, target: &mut Option<String>) -> Result<(), String> {
    if let Some(value) = value.get(key).filter(|v| **v != Json::Null) {
        let text = value
            .as_str()
            .ok_or_else(|| format!("{key} must be a string"))?;
        if target.as_deref().is_some_and(|previous| previous != text) {
            return Err(format!("conflicting {key} values in stream"));
        }
        *target = Some(text.to_string());
    }
    Ok(())
}

fn insert(value: &mut Json, key: String, item: Json) {
    if let Json::Object(fields) = value {
        fields.insert(key, item);
    }
}

fn valid_function(fields: &BTreeMap<String, Json>) -> bool {
    fields
        .get("name")
        .and_then(Json::as_str)
        .is_some_and(|name| !name.is_empty())
        && fields
            .get("arguments")
            .and_then(Json::as_str)
            .is_some_and(|args| matches!(Json::parse(args.as_bytes()), Ok(Json::Object(_))))
}
