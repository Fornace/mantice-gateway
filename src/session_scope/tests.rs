use super::*;

fn request(name: &str, id: &str) -> HttpRequest {
    HttpRequest {
        method: "POST".into(),
        path: "/v1/chat/completions".into(),
        headers: HashMap::from([(name.into(), id.into())]),
        body: br#"{"messages":[{"role":"user","content":"same prompt"}]}"#.to_vec(),
    }
}

fn scope(request: &HttpRequest, token: Option<&str>, model: &str) -> Option<String> {
    SessionScope::from_request(request, token, model).map(|scope| scope.0)
}

#[test]
fn explicit_scope_is_isolated_and_content_independent() {
    let mut first = request(HEADER, "session-one");
    let second = request(HEADER, "session-two");
    let original = scope(&first, Some("token-a"), "route").unwrap();
    assert_eq!(original.len(), 64);
    assert_ne!(
        Some(original.clone()),
        scope(&second, Some("token-a"), "route")
    );
    assert_ne!(
        Some(original.clone()),
        scope(&first, Some("token-b"), "route")
    );
    assert_ne!(
        Some(original.clone()),
        scope(&first, Some("token-a"), "other")
    );
    first.body = br#"{"input":"compacted conversation","prompt_cache_key":"changed"}"#.to_vec();
    assert_eq!(
        Some(original.clone()),
        scope(&first, Some("token-a"), "route")
    );
    assert_eq!(
        Some(original),
        scope(
            &request("X-Mantice-Session-ID", "session-one"),
            Some("token-a"),
            "route"
        )
    );
}

#[test]
fn scope_never_falls_back_to_cache_or_request_identity() {
    for name in [
        "x-session-affinity",
        "x-request-id",
        "x-client-request-id",
        "x-session-id",
    ] {
        assert!(scope(&request(name, "shared"), Some("token"), "route").is_none());
    }
    let request = request(HEADER, "session-one");
    assert!(scope(&request, None, "route").is_none());
    assert!(scope(&request, Some(""), "route").is_none());
}

#[test]
fn scope_rejects_ambiguous_and_unbounded_values() {
    for id in [
        "",
        " ",
        "a,b",
        "a b",
        "a\nb",
        "a\rb",
        "café",
        "a/b",
        &"x".repeat(129),
    ] {
        assert!(
            scope(&request(HEADER, id), Some("token"), "route").is_none(),
            "{id:?}"
        );
    }
    assert!(scope(&request(HEADER, &"x".repeat(128)), Some("token"), "route").is_some());
    let mut duplicate = request(HEADER, "session-one");
    duplicate
        .headers
        .insert("X-Mantice-Session-ID".into(), "session-one".into());
    assert!(scope(&duplicate, Some("token"), "route").is_none());
}

#[test]
fn wire_duplicates_cannot_become_a_valid_last_value() {
    for second in ["session-one", "session-two"] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let request = match read_request(&mut connection, HttpReadTimeouts::default()) {
                Ok(request) => request,
                Err(_) => panic!("valid fixture HTTP request"),
            };
            scope(&request, Some("token"), "route")
        });
        let mut client = TcpStream::connect(address).unwrap();
        write!(client, "POST /v1/chat/completions HTTP/1.1\r\nHost: localhost\r\nX-Mantice-Session-ID: session-one\r\nx-mantice-session-id: {second}\r\nContent-Length: 0\r\n\r\n").unwrap();
        assert!(worker.join().unwrap().is_none());
    }
}
