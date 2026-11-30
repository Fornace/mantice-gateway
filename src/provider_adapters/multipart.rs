use std::collections::BTreeMap;

fn replace_all(line: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    let mut output = Vec::with_capacity(line.len());
    let mut offset = 0;
    while offset < line.len() {
        let Some(relative) = line[offset..]
            .windows(needle.len())
            .position(|window| window == needle)
        else {
            output.extend_from_slice(&line[offset..]);
            break;
        };
        let index = offset + relative;
        output.extend_from_slice(&line[offset..index]);
        output.extend_from_slice(replacement);
        offset = index + needle.len();
    }
    output
}

pub(super) fn rewrite_fields(body: &mut Vec<u8>, fields: &BTreeMap<String, String>) -> bool {
    if fields.is_empty() {
        return false;
    }
    let mut output = Vec::with_capacity(body.len());
    let mut changed = false;
    for line in body.split_inclusive(|byte| *byte == b'\n') {
        if !line.starts_with(b"Content-Disposition:") {
            output.extend_from_slice(line);
            continue;
        }
        let mut rewritten = line.to_vec();
        for (from, to) in fields {
            let needle = format!("name=\"{from}\"");
            let replacement = format!("name=\"{to}\"");
            let next = replace_all(&rewritten, needle.as_bytes(), replacement.as_bytes());
            changed |= next != rewritten;
            rewritten = next;
        }
        output.extend_from_slice(&rewritten);
    }
    if changed {
        *body = output;
    }
    changed
}
