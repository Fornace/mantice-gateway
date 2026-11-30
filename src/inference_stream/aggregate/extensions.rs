//! Preserve provider extensions conservatively when their aggregation is unknown.
use super::*;

pub(super) fn merge(fields: &mut BTreeMap<String, Json>, key: &str, value: &Json) {
    let Some(previous) = fields.get_mut(key) else {
        fields.insert(key.to_string(), value.clone());
        return;
    };
    match (previous, value) {
        (Json::String(previous), Json::String(next)) if !matches!(key, "id" | "type" | "name") => {
            previous.push_str(next)
        }
        (Json::Array(previous), Json::Array(next)) => previous.extend_from_slice(next),
        (Json::Object(previous), Json::Object(next)) => {
            for (key, value) in next {
                merge(previous, key, value);
            }
        }
        (previous, next) if previous == next => {}
        (previous, next) => {
            *previous = next.clone();
            warn("Some provider extension fields could not be combined; kept their latest values.");
        }
    }
}

pub(super) fn warn(message: &str) {
    crate::adapter_warnings::note(message);
}
