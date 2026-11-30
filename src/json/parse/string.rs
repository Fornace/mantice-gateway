use super::*;

impl JsonParser<'_> {
    pub(crate) fn string(&mut self) -> Result<String, String> {
        if self.peek() != Some(b'"') {
            return Err(format!("expected string at {}", self.index));
        }
        self.index += 1;
        let mut output = String::new();
        while let Some(value) = self.peek() {
            self.index += 1;
            match value {
                b'"' => return Ok(output),
                b'\\' => {
                    let escaped = self.peek().ok_or("unterminated escape")?;
                    self.index += 1;
                    output.push(match escaped {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{0008}',
                        b'f' => '\u{000c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => self.unicode_escape()?,
                        _ => return Err("invalid escape".into()),
                    });
                }
                value if value < 0x20 => return Err("control byte in string".into()),
                value if value < 0x80 => output.push(value as char),
                _ => {
                    // Validate just this scalar, never the complete remaining
                    // request for every character (quadratic for Unicode text).
                    let width = match value {
                        0xc2..=0xdf => 2,
                        0xe0..=0xef => 3,
                        0xf0..=0xf4 => 4,
                        _ => return Err("invalid UTF-8".into()),
                    };
                    let start = self.index - 1;
                    let bytes = self
                        .input
                        .get(start..start + width)
                        .ok_or("invalid UTF-8")?;
                    let scalar = std::str::from_utf8(bytes).map_err(|_| "invalid UTF-8")?;
                    output.push_str(scalar);
                    self.index = start + width;
                }
            }
        }
        Err("unterminated string".into())
    }

    fn unicode_escape(&mut self) -> Result<char, String> {
        let first = self.hex4()?;
        let scalar = if (0xd800..=0xdbff).contains(&first) {
            if self.input.get(self.index..self.index + 2) != Some(b"\\u") {
                return Err("missing low unicode surrogate".into());
            }
            self.index += 2;
            let second = self.hex4()?;
            if !(0xdc00..=0xdfff).contains(&second) {
                return Err("invalid low unicode surrogate".into());
            }
            0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
        } else {
            first
        };
        // Reject lone low surrogates instead of silently replacing user text.
        char::from_u32(scalar).ok_or_else(|| "invalid unicode".into())
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let bytes = self
            .input
            .get(self.index..self.index + 4)
            .ok_or("short unicode escape")?;
        let mut value = 0_u32;
        for byte in bytes {
            value = value * 16
                + match byte {
                    b'0'..=b'9' => (byte - b'0') as u32,
                    b'a'..=b'f' => (byte - b'a' + 10) as u32,
                    b'A'..=b'F' => (byte - b'A' + 10) as u32,
                    _ => return Err("invalid unicode escape".into()),
                };
        }
        self.index += 4;
        Ok(value)
    }
}
