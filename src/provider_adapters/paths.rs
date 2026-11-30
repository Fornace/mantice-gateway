use crate::Json;

#[derive(Clone, Debug)]
pub(super) enum Segment {
    Key(String),
    Any,
}

pub(super) fn parse(path: &str) -> Result<Vec<Segment>, String> {
    if path.is_empty() || path == "/" {
        return Ok(Vec::new());
    }
    if !path.starts_with('/') || path.len() > 512 {
        return Err("adapter rule path must be a bounded JSON pointer".to_string());
    }
    path[1..]
        .split('/')
        .map(|part| {
            if part == "*" {
                Ok(Segment::Any)
            } else if part.is_empty() {
                Err("adapter rule path contains an empty segment".to_string())
            } else {
                Ok(Segment::Key(part.replace("~1", "/").replace("~0", "~")))
            }
        })
        .collect()
}

pub(super) fn visit_mut(
    value: &mut Json,
    path: &[Segment],
    key: &str,
    visit: &mut impl FnMut(&mut Json, &str),
) {
    let Some((head, tail)) = path.split_first() else {
        visit(value, key);
        return;
    };
    match (head, value) {
        (Segment::Key(field), Json::Object(object)) => {
            if let Some(next) = object.get_mut(field) {
                let next_key = format!("{key}/{field}");
                visit_mut(next, tail, &next_key, visit);
            }
        }
        (Segment::Any, Json::Array(values)) => {
            for (index, next) in values.iter_mut().enumerate() {
                visit_mut(next, tail, &format!("{key}/{index}"), visit);
            }
        }
        (Segment::Any, Json::Object(object)) => {
            for (field, next) in object.iter_mut() {
                visit_mut(next, tail, &format!("{key}/{field}"), visit);
            }
        }
        _ => {}
    }
}
