use crate::*;

mod string;

pub struct JsonParser<'a> {
    pub input: &'a [u8],
    pub index: usize,
    pub remaining_depth: usize,
}
impl JsonParser<'_> {
    pub fn value(&mut self) -> Result<Json, String> {
        if self.remaining_depth == 0 {
            return Err("JSON nesting exceeds parser limit".into());
        }
        self.remaining_depth -= 1;
        self.whitespace();
        let result = match self.peek() {
            Some(b'n') => {
                self.literal(b"null")?;
                Ok(Json::Null)
            }
            Some(b't') => {
                self.literal(b"true")?;
                Ok(Json::Bool(true))
            }
            Some(b'f') => {
                self.literal(b"false")?;
                Ok(Json::Bool(false))
            }
            Some(b'"') => Ok(Json::String(self.string()?)),
            Some(b'[') => self.array(),
            Some(b'{') => self.object_value(),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(value) => Err(format!("unexpected byte {value} at {}", self.index)),
            None => Err("unexpected end of JSON".to_string()),
        };
        self.remaining_depth += 1;
        result
    }

    pub(crate) fn array(&mut self) -> Result<Json, String> {
        self.index += 1;
        let mut values = Vec::new();
        loop {
            self.whitespace();
            if self.peek() == Some(b']') {
                self.index += 1;
                return Ok(Json::Array(values));
            }
            values.push(self.value()?);
            self.whitespace();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b']') => {
                    self.index += 1;
                    return Ok(Json::Array(values));
                }
                _ => return Err(format!("expected comma or ] at {}", self.index)),
            }
        }
    }

    pub(crate) fn object_value(&mut self) -> Result<Json, String> {
        self.index += 1;
        let mut output = BTreeMap::new();
        loop {
            self.whitespace();
            if self.peek() == Some(b'}') {
                self.index += 1;
                return Ok(Json::Object(output));
            }
            let key = self.string()?;
            self.whitespace();
            if self.peek() != Some(b':') {
                return Err(format!("expected colon at {}", self.index));
            }
            self.index += 1;
            output.insert(key, self.value()?);
            self.whitespace();
            match self.peek() {
                Some(b',') => self.index += 1,
                Some(b'}') => {
                    self.index += 1;
                    return Ok(Json::Object(output));
                }
                _ => return Err(format!("expected comma or }} at {}", self.index)),
            }
        }
    }

    pub(crate) fn number(&mut self) -> Result<Json, String> {
        let start = self.index;
        if self.peek() == Some(b'-') {
            self.index += 1;
        }
        self.digits();
        if self.peek() == Some(b'.') {
            self.index += 1;
            self.digits();
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.index += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.index += 1;
            }
            self.digits();
        }
        let value = std::str::from_utf8(&self.input[start..self.index])
            .map_err(|_| "invalid number".to_string())?;
        value
            .parse::<f64>()
            .map_err(|_| "invalid number".to_string())?;
        Ok(Json::Number(value.to_string()))
    }

    pub(crate) fn digits(&mut self) {
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.index += 1;
        }
    }

    pub(crate) fn literal(&mut self, literal: &[u8]) -> Result<(), String> {
        if self.input.get(self.index..self.index + literal.len()) == Some(literal) {
            self.index += literal.len();
            Ok(())
        } else {
            Err(format!("invalid literal at {}", self.index))
        }
    }

    pub fn whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\n' | b'\r' | b'\t')) {
            self.index += 1;
        }
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.input.get(self.index).copied()
    }
}
