//! Narrow, fail-loud parser for S3 ListObjectsV2 XML; no external dependency.
use super::*;

pub(super) struct Object {
    pub(super) key: String,
    pub(super) size: u64,
}
pub(super) struct Page {
    pub(super) bucket: String,
    pub(super) prefix: String,
    pub(super) objects: Vec<Object>,
    pub(super) next: Option<String>,
}
struct Element {
    name: String,
    text: String,
    children: Vec<Element>,
}
impl Element {
    fn one(&self, name: &str) -> BatchResult<&Element> {
        let mut found = self.children.iter().filter(|child| child.name == name);
        let element = found
            .next()
            .ok_or_else(|| BatchError::from(format!("S3 listing XML missing {name}")))?;
        if found.next().is_some() || !element.children.is_empty() {
            return Err(format!("S3 listing XML has invalid scalar {name}").into());
        }
        Ok(element)
    }
    fn scalar(&self, name: &str) -> BatchResult<&str> {
        Ok(&self.one(name)?.text)
    }
}

pub(super) fn listing(bytes: &[u8]) -> BatchResult<Page> {
    let source = std::str::from_utf8(bytes).map_err(|e| BatchError::from(e.to_string()))?;
    let root = parse(source)?;
    if root.name != "ListBucketResult" {
        return Err("S3 listing XML root is not ListBucketResult".into());
    }
    if root.scalar("EncodingType")? != "url" {
        return Err("S3 listing ignored requested URL encoding".into());
    }
    let decode = |value: &str| {
        percent_decode_only(value)
            .ok_or_else(|| BatchError::from("S3 listing percent encoding invalid"))
    };
    let mut objects = Vec::new();
    for child in root
        .children
        .iter()
        .filter(|child| child.name == "Contents")
    {
        objects.push(Object {
            key: decode(child.scalar("Key")?)?,
            size: child
                .scalar("Size")?
                .parse::<u64>()
                .map_err(|e| BatchError::from(e.to_string()))?,
        });
    }
    let next = match root.scalar("IsTruncated")? {
        "true" => {
            let value = root.scalar("NextContinuationToken")?;
            if value.is_empty() {
                return Err("S3 listing continuation token is empty".into());
            }
            Some(value.into())
        }
        "false" => None,
        _ => return Err("S3 listing IsTruncated is not boolean".into()),
    };
    Ok(Page {
        bucket: root.scalar("Name")?.into(),
        prefix: decode(root.scalar("Prefix")?)?,
        objects,
        next,
    })
}

fn parse(source: &str) -> BatchResult<Element> {
    let mut source = source.strip_prefix('\u{feff}').unwrap_or(source);
    let mut stack: Vec<Element> = Vec::new();
    let mut root = None;
    while !source.is_empty() {
        if let Some(rest) = source.strip_prefix("<?xml") {
            if root.is_some() || !stack.is_empty() {
                return Err("S3 XML declaration occurs inside document".into());
            }
            let (_, remainder) = rest
                .split_once("?>")
                .ok_or("S3 XML declaration is unclosed")?;
            source = remainder;
            continue;
        }
        if let Some(rest) = source.strip_prefix("<!--") {
            source = rest
                .split_once("-->")
                .ok_or("S3 XML comment is unclosed")?
                .1;
            continue;
        }
        if let Some(rest) = source.strip_prefix('<') {
            let (tag, remainder) = rest.split_once('>').ok_or("S3 XML tag is unclosed")?;
            source = remainder;
            if let Some(close) = tag.strip_prefix('/') {
                let node = stack.pop().ok_or("S3 XML unexpected closing tag")?;
                if close.trim() != node.name {
                    return Err("S3 XML tags are mismatched".into());
                }
                attach(&mut stack, &mut root, node)?;
            } else {
                let self_closing = tag.ends_with('/');
                let tag = tag.strip_suffix('/').unwrap_or(tag).trim();
                let (name, attributes) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
                if name.is_empty()
                    || !name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                {
                    return Err("S3 XML tag name is invalid or DTD is unsupported".into());
                }
                // Only the documented default root namespace may have an attribute.
                if !attributes.is_empty() {
                    let namespace = attributes
                        .trim()
                        .strip_prefix("xmlns=")
                        .ok_or("S3 XML unexpected attributes")?;
                    if name != "ListBucketResult"
                        || !stack.is_empty()
                        || !matches!(
                            namespace,
                            "\"http://s3.amazonaws.com/doc/2006-03-01/\""
                                | "'http://s3.amazonaws.com/doc/2006-03-01/'"
                        )
                    {
                        return Err("S3 XML namespace attribute is invalid".into());
                    }
                }
                let node = Element {
                    name: name.into(),
                    text: String::new(),
                    children: Vec::new(),
                };
                if self_closing {
                    attach(&mut stack, &mut root, node)?;
                } else {
                    stack.push(node);
                }
            }
        } else {
            let end = source.find('<').unwrap_or(source.len());
            let text = unescape(&source[..end])?;
            if let Some(node) = stack.last_mut() {
                node.text.push_str(&text);
            } else if !text.trim().is_empty() {
                return Err("S3 XML text outside root".into());
            }
            source = &source[end..];
        }
    }
    if !stack.is_empty() {
        return Err("S3 XML document is truncated".into());
    }
    root.ok_or_else(|| BatchError::from("S3 XML document has no root"))
}
fn attach(stack: &mut [Element], root: &mut Option<Element>, node: Element) -> BatchResult<()> {
    if let Some(parent) = stack.last_mut() {
        parent.children.push(node);
    } else if root.is_none() {
        *root = Some(node);
    } else {
        return Err("S3 XML has multiple roots".into());
    }
    Ok(())
}
fn unescape(mut value: &str) -> BatchResult<String> {
    let mut text = String::new();
    while let Some(index) = value.find('&') {
        text.push_str(&value[..index]);
        let (entity, rest) = value[index + 1..]
            .split_once(';')
            .ok_or("S3 XML entity is unclosed")?;
        let character = match entity {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let number = if let Some(hex) = entity.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16)
                } else if let Some(decimal) = entity.strip_prefix('#') {
                    decimal.parse::<u32>()
                } else {
                    return Err("S3 XML entity is unsupported".into());
                };
                number
                    .ok()
                    .and_then(char::from_u32)
                    .ok_or("S3 XML character reference invalid")?
            }
        };
        text.push(character);
        value = rest;
    }
    text.push_str(value);
    Ok(text)
}
