//! Request-scoped, bounded notices for best-effort adapter compatibility.
use crate::*;
use std::cell::RefCell;

#[derive(Default)]
struct State {
    all: Vec<String>,
    pending: Vec<String>,
}
thread_local! { static CURRENT: RefCell<Option<State>> = const { RefCell::new(None) }; }
pub struct Scope(Option<State>);
impl Default for Scope {
    fn default() -> Self {
        Self::new()
    }
}

impl Scope {
    pub fn new() -> Self {
        Self(CURRENT.with(|v| v.replace(Some(State::default()))))
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        CURRENT.with(|v| {
            v.replace(self.0.take());
        });
    }
}
pub fn note(message: &str) {
    let message: String = message
        .chars()
        .take(240)
        .filter(|c| !c.is_control())
        .collect();
    if message.is_empty() {
        return;
    }
    CURRENT.with(|v| {
        if let Some(state) = v.borrow_mut().as_mut()
            && state.all.len() < 12
            && !state.all.contains(&message)
        {
            state.all.push(message.clone());
            state.pending.push(message);
        }
    });
}
pub fn all() -> Vec<String> {
    CURRENT.with(|v| {
        v.borrow()
            .as_ref()
            .map(|s| s.all.clone())
            .unwrap_or_default()
    })
}
fn array(messages: Vec<String>) -> Json {
    Json::Array(messages.into_iter().map(Json::string).collect())
}
pub fn stream_prefix(content_type: &str) -> Vec<u8> {
    if !content_type.contains("text/event-stream") {
        return Vec::new();
    }
    let pending = CURRENT.with(|v| {
        v.borrow_mut()
            .as_mut()
            .map(|s| std::mem::take(&mut s.pending))
            .unwrap_or_default()
    });
    if pending.is_empty() {
        return Vec::new();
    }
    format!(": mantice-warning {}\n\n", array(pending).encode()).into_bytes()
}
pub fn attach(response: &mut HttpResponse) {
    let warnings = all();
    if warnings.is_empty() || response.status == 0 {
        return;
    }
    let warnings = array(warnings);
    response
        .headers
        .push(("x-mantice-adapter-warnings".into(), warnings.encode()));
    if response.content_type.contains("application/json") {
        if let Ok(Json::Object(mut body)) = Json::parse(&response.body) {
            body.insert("mantice_warnings".into(), warnings);
            response.body = Json::Object(body).encode().into_bytes();
        }
    } else if response.content_type.contains("text/event-stream") {
        let mut body = stream_prefix(&response.content_type);
        body.append(&mut response.body);
        response.body = body;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notices_are_bounded_deduplicated_and_scoped() {
        assert!(all().is_empty());
        {
            let _scope = Scope::new();
            note("thinking adjusted");
            note("thinking adjusted");
            assert_eq!(all(), vec!["thinking adjusted"]);
            let prefix = stream_prefix("text/event-stream");
            assert!(
                String::from_utf8(prefix)
                    .unwrap()
                    .contains("thinking adjusted")
            );
            assert!(stream_prefix("text/event-stream").is_empty());
            {
                let _child = Scope::new();
                assert!(all().is_empty());
                note("child");
            }
            assert_eq!(all(), vec!["thinking adjusted"]);
            for i in 0..20 {
                note(&format!("field {i}"));
            }
            assert_eq!(all().len(), 12);
        }
        assert!(all().is_empty());
    }
    #[test]
    fn body_header_and_stream_notices_preserve_output() {
        let _scope = Scope::new();
        note("stop ignored by selected adapter");
        let mut response = HttpResponse::json(200, object([("answer", Json::string("OK"))]));
        attach(&mut response);
        assert!(String::from_utf8_lossy(&response.body).contains("OK"));
        assert!(
            response
                .headers
                .iter()
                .any(|(k, _)| k == "x-mantice-adapter-warnings")
        );
        let mut response =
            HttpResponse::text(200, "text/event-stream", b"data: output\n\n".to_vec());
        attach(&mut response);
        assert!(response.body.ends_with(b"data: output\n\n"));
        assert!(response.body.starts_with(b": mantice-warning "));
    }
}
