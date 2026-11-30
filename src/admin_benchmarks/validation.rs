use super::*;

const MAX_MODEL_CHARS: usize = 200;
const MAX_PROMPT_CHARS: usize = 4_000;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BenchmarkRequest {
    pub(crate) suite: String,
    pub(crate) model: String,
    pub(crate) prompt: Option<String>,
    pub(crate) apis: Vec<String>,
}

impl BenchmarkRequest {
    pub(crate) fn parse(body: &[u8]) -> Result<Self, String> {
        let value = Json::parse(body).map_err(|error| format!("invalid JSON: {error}"))?;
        Self::from_json(&value)
    }

    pub(crate) fn from_json(value: &Json) -> Result<Self, String> {
        let fields = value
            .as_object()
            .ok_or_else(|| "benchmark request must be a JSON object".to_string())?;
        for key in fields.keys() {
            if !matches!(key.as_str(), "suite" | "model" | "prompt" | "apis") {
                return Err(format!("unknown benchmark request field: {key}"));
            }
        }
        let suite = required_text(fields, "suite", 32, false)?;
        let model = required_text(fields, "model", MAX_MODEL_CHARS, false)?;
        match suite.as_str() {
            "pace" => {
                if fields.contains_key("apis") {
                    return Err("apis is only valid for api-compatibility runs".to_string());
                }
                Ok(Self {
                    suite,
                    model,
                    prompt: Some(required_text(fields, "prompt", MAX_PROMPT_CHARS, true)?),
                    apis: Vec::new(),
                })
            }
            "api-compatibility" => {
                if fields.contains_key("prompt") {
                    return Err("prompt is only valid for pace runs".to_string());
                }
                Ok(Self {
                    suite,
                    model,
                    prompt: None,
                    apis: normalized_apis(fields.get("apis"))?,
                })
            }
            _ => Err("suite must be pace or api-compatibility".to_string()),
        }
    }

    pub(crate) fn total(&self) -> u64 {
        if self.suite == "pace" {
            1
        } else {
            self.apis.len() as u64
        }
    }

    pub(crate) fn to_json(&self) -> Json {
        let mut fields = Json::object();
        fields.insert("suite".to_string(), Json::string(&self.suite));
        fields.insert("model".to_string(), Json::string(&self.model));
        if let Some(prompt) = &self.prompt {
            fields.insert("prompt".to_string(), Json::string(prompt));
        } else {
            fields.insert(
                "apis".to_string(),
                Json::Array(self.apis.iter().map(Json::string).collect()),
            );
        }
        Json::Object(fields)
    }
}

fn required_text(
    fields: &BTreeMap<String, Json>,
    key: &str,
    max_chars: usize,
    multiline: bool,
) -> Result<String, String> {
    let raw = fields
        .get(key)
        .ok_or_else(|| format!("{key} is required"))?
        .as_str()
        .ok_or_else(|| format!("{key} must be a string"))?;
    let value = raw.trim();
    if value.is_empty() {
        return Err(format!("{key} must not be empty"));
    }
    if value.chars().count() > max_chars {
        return Err(format!("{key} must be at most {max_chars} characters"));
    }
    if value.chars().any(|character| {
        character.is_control() && !(multiline && matches!(character, '\n' | '\r' | '\t'))
    }) {
        return Err(format!("{key} contains unsupported control characters"));
    }
    Ok(value.to_string())
}

fn normalized_apis(value: Option<&Json>) -> Result<Vec<String>, String> {
    let rows = value
        .ok_or_else(|| "apis is required".to_string())?
        .as_array()
        .ok_or_else(|| "apis must be an array".to_string())?;
    if rows.is_empty() {
        return Err("apis must contain at least one API".to_string());
    }
    let mut requested = BTreeSet::new();
    for row in rows {
        let api = row
            .as_str()
            .ok_or_else(|| "every apis entry must be a string".to_string())?;
        if !SAFE_APIS.contains(&api) {
            return Err(format!("unsupported benchmark API: {api}"));
        }
        if !requested.insert(api) {
            return Err(format!("duplicate benchmark API: {api}"));
        }
    }
    Ok(SAFE_APIS
        .iter()
        .filter(|api| requested.contains(**api))
        .map(|api| api.to_string())
        .collect())
}
