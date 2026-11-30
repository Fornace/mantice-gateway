fn token(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
}

fn whitespace(bytes: &mut &[u8]) {
    while bytes
        .first()
        .is_some_and(|byte| matches!(byte, b' ' | b'\t'))
    {
        *bytes = &bytes[1..];
    }
}

fn take_token(bytes: &mut &[u8]) -> bool {
    let length = bytes.iter().take_while(|byte| token(**byte)).count();
    *bytes = &bytes[length..];
    length > 0
}

fn value(bytes: &mut &[u8]) -> bool {
    if bytes.first() != Some(&b'"') {
        return take_token(bytes);
    }
    *bytes = &bytes[1..];
    while let Some((&byte, rest)) = bytes.split_first() {
        *bytes = rest;
        match byte {
            b'"' => return true,
            b'\\' => {
                let Some((&escaped, rest)) = bytes.split_first() else {
                    return false;
                };
                if escaped != b'\t' && !(escaped >= b' ' && escaped != 127) {
                    return false;
                }
                *bytes = rest;
            }
            b'\t' | b' ' | b'!' | b'#'..=b'[' | b']'..=b'~' | 128..=255 => {}
            _ => return false,
        }
    }
    false
}

pub(super) fn chunk_length(mut bytes: &[u8]) -> Result<usize, &'static str> {
    let digits = bytes
        .iter()
        .take_while(|byte| byte.is_ascii_hexdigit())
        .count();
    if digits == 0 {
        return Err("invalid chunk size");
    }
    let mut length = 0usize;
    for byte in &bytes[..digits] {
        let digit = if byte.is_ascii_digit() {
            byte - b'0'
        } else {
            byte.to_ascii_lowercase() - b'a' + 10
        };
        length = length
            .checked_mul(16)
            .and_then(|length| length.checked_add(digit as usize))
            .ok_or("chunk size overflow")?;
    }
    bytes = &bytes[digits..];
    while !bytes.is_empty() {
        whitespace(&mut bytes);
        if bytes.first() != Some(&b';') {
            return Err("invalid chunk extension");
        }
        bytes = &bytes[1..];
        whitespace(&mut bytes);
        if !take_token(&mut bytes) {
            return Err("invalid chunk extension name");
        }
        let after_name = bytes;
        whitespace(&mut bytes);
        if bytes.first() == Some(&b'=') {
            bytes = &bytes[1..];
            whitespace(&mut bytes);
            if !value(&mut bytes) {
                return Err("invalid chunk extension value");
            }
        } else {
            // Whitespace belongs to a following semicolon or equals sign,
            // not to a suffix that can silently swallow invalid trailing BWS.
            bytes = after_name;
        }
    }
    Ok(length)
}

pub(super) fn valid_trailer(bytes: &[u8]) -> bool {
    let Some(colon) = bytes.iter().position(|byte| *byte == b':') else {
        return false;
    };
    colon > 0
        && bytes[..colon].iter().all(|byte| token(*byte))
        && bytes[colon + 1..]
            .iter()
            .all(|byte| *byte == b'\t' || (*byte >= b' ' && *byte != 127))
}
