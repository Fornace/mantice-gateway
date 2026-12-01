use crate::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Json {
    #[default]
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(BTreeMap<String, Json>),
}

impl Json {
    pub fn parse(input: &[u8]) -> Result<Self, String> {
        Self::parse_with_depth_limit(input, 128)
    }

    pub fn parse_with_depth_limit(input: &[u8], limit: usize) -> Result<Self, String> {
        let mut parser = JsonParser {
            input,
            index: 0,
            remaining_depth: limit,
        };
        let value = parser.value()?;
        parser.whitespace();
        if parser.index != input.len() {
            return Err(format!("unexpected byte at {}", parser.index));
        }
        Ok(value)
    }

    pub fn object() -> BTreeMap<String, Json> {
        BTreeMap::new()
    }

    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(object) => object.get(key),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Json> {
        match self {
            Json::Object(object) => object.get_mut(key),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Json::Number(value) => value.parse().ok(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Number(value) => value.parse().ok(),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Json]> {
        match self {
            Json::Array(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&BTreeMap<String, Json>> {
        match self {
            Json::Object(values) => Some(values),
            _ => None,
        }
    }

    pub fn string(value: impl Into<String>) -> Self {
        Json::String(value.into())
    }

    pub fn number(value: impl ToString) -> Self {
        Json::Number(value.to_string())
    }

    pub fn encode(&self) -> String {
        // Avoid geometric growth and almost-double retained wire buffers for
        // large conversations just beyond an allocation-size boundary.
        let mut output = String::with_capacity(self.encoded_len());
        self.write_json(&mut output);
        output
    }

    pub fn write_json(&self, output: &mut String) {
        match self {
            Json::Null => output.push_str("null"),
            Json::Bool(value) => output.push_str(if *value { "true" } else { "false" }),
            Json::Number(value) => output.push_str(value),
            Json::String(value) => {
                output.push('"');
                for character in value.chars() {
                    match character {
                        '"' => output.push_str("\\\""),
                        '\\' => output.push_str("\\\\"),
                        '\n' => output.push_str("\\n"),
                        '\r' => output.push_str("\\r"),
                        '\t' => output.push_str("\\t"),
                        value if value < ' ' => {
                            output.push_str(&format!("\\u{:04x}", value as u32));
                        }
                        value => output.push(value),
                    }
                }
                output.push('"');
            }
            Json::Array(values) => {
                output.push('[');
                for (index, value) in values.iter().enumerate() {
                    if index > 0 {
                        output.push(',');
                    }
                    value.write_json(output);
                }
                output.push(']');
            }
            Json::Object(object) => {
                output.push('{');
                for (index, (key, value)) in object.iter().enumerate() {
                    if index > 0 {
                        output.push(',');
                    }
                    Json::String(key.clone()).write_json(output);
                    output.push(':');
                    value.write_json(output);
                }
                output.push('}');
            }
        }
    }
}
