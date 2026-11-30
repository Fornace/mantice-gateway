use super::*;

mod degradation;

struct Fixture(Database);
impl Fixture {
    fn new() -> Self {
        Self(Database::new(format!("/tmp/mantice-signatures-{}.db", random_secret())).unwrap())
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", self.0.path));
        }
    }
}

fn signed_call(id: &str, signature: &str) -> Json {
    object([
        ("id", Json::string(id)),
        ("type", Json::string("function")),
        (
            "function",
            object([
                ("name", Json::string("bash")),
                ("arguments", Json::string("{}")),
            ]),
        ),
        (
            "extra_content",
            object([(
                "google",
                object([("thought_signature", Json::string(signature))]),
            )]),
        ),
    ])
}

#[test]
fn harvest_and_inject_round_trip() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"round-trip");
    let response = object([(
        "choices",
        Json::Array(vec![object([(
            "message",
            object([
                ("role", Json::string("assistant")),
                (
                    "tool_calls",
                    Json::Array(vec![signed_call("call_x", "sig-1")]),
                ),
            ]),
        )])]),
    )]);
    harvest_json(&fixture.0, Some(&scope), &response, true).unwrap();
    let reopened = Database::new(fixture.0.path.to_string()).unwrap();

    let mut request = object([(
        "messages",
        Json::Array(vec![
            object([
                ("role", Json::string("user")),
                ("content", Json::string("hi")),
            ]),
            object([
                ("role", Json::string("assistant")),
                ("content", Json::Null),
                (
                    "tool_calls",
                    Json::Array(vec![object([
                        ("id", Json::string("call_x")),
                        ("type", Json::string("function")),
                        (
                            "function",
                            object([
                                ("name", Json::string("bash")),
                                ("arguments", Json::string("{}")),
                            ]),
                        ),
                    ])]),
                ),
            ]),
        ]),
    )]);
    assert_eq!(
        inject_openai(&reopened, Some(&scope), &mut request).unwrap(),
        1
    );
    let signature = request
        .get("messages")
        .and_then(Json::as_array)
        .and_then(|messages| messages.get(1))
        .and_then(|message| message.get("tool_calls"))
        .and_then(Json::as_array)
        .and_then(|calls| calls.first())
        .and_then(|call| call.get("extra_content"))
        .and_then(|extra| extra.get("google"))
        .and_then(|google| google.get("thought_signature"));
    assert_eq!(signature, Some(&Json::string("sig-1")));
}

fn delta_frame(calls: Vec<Json>) -> String {
    format!(
        "data: {}\n\n",
        object([(
            "choices",
            Json::Array(vec![object([(
                "delta",
                object([("tool_calls", Json::Array(calls))])
            )])]),
        )])
        .encode()
    )
}

/// Providers that emit one call per frame with an id and no `index` used to
/// collapse onto slot 0, where the second call read as the first call changing
/// its id and failed the whole request with "conflicting streamed tool-call
/// ids" — observed in production against both Gemini and dashscope routes.
#[test]
fn parallel_calls_without_an_index_keep_their_own_signatures() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"no-index");
    let stream = format!(
        "{}{}data: [DONE]\n\n",
        delta_frame(vec![signed_call("call_a", "sig-a")]),
        delta_frame(vec![signed_call("call_b", "sig-b")]),
    );
    Collector::new(true)
        .push(stream.as_bytes(), &fixture.0, Some(&scope))
        .unwrap();
    let wanted = BTreeSet::from(["call_a".to_string(), "call_b".to_string()]);
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_a").map(String::as_str), Some("sig-a"));
    assert_eq!(found.get("call_b").map(String::as_str), Some("sig-b"));
}

/// Argument-only continuations carry neither an index nor an id, and must land
/// back on the call the previous fragment opened.
#[test]
fn argument_continuations_rejoin_the_open_call() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"continuation");
    let stream = format!(
        "{}{}data: [DONE]\n\n",
        delta_frame(vec![signed_call("call_c", "sig-c")]),
        delta_frame(vec![object([(
            "function",
            object([("arguments", Json::string("{\"a\":1}"))])
        )])]),
    );
    Collector::new(true)
        .push(stream.as_bytes(), &fixture.0, Some(&scope))
        .unwrap();
    let found =
        storage::load(&fixture.0, Some(&scope), &BTreeSet::from(["call_c".into()])).unwrap();
    assert_eq!(found.get("call_c").map(String::as_str), Some("sig-c"));
}

/// An id of an unexpected type is unreadable, not fatal: the completion is
/// still delivered and only that one slot goes unrecorded.
#[test]
fn an_unreadable_id_never_withholds_the_completion() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"unreadable");
    let stream = format!(
        "{}data: [DONE]\n\n",
        delta_frame(vec![object([
            ("id", Json::number(7)),
            ("type", Json::string("function")),
        ])]),
    );
    Collector::new(false)
        .push(stream.as_bytes(), &fixture.0, Some(&scope))
        .unwrap();
}

#[test]
fn sse_frame_harvests_delta_calls() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"stream");
    let frame = format!(
        "data: {}\n\ndata: [DONE]\n\n",
        object([(
            "choices",
            Json::Array(vec![object([(
                "delta",
                object([(
                    "tool_calls",
                    Json::Array(vec![signed_call("call_y", "sig-2")])
                )]),
            )])]),
        )])
        .encode()
    );
    Collector::new(true)
        .push(frame.as_bytes(), &fixture.0, Some(&scope))
        .unwrap();
    let found =
        storage::load(&fixture.0, Some(&scope), &BTreeSet::from(["call_y".into()])).unwrap();
    assert_eq!(found.get("call_y").map(String::as_str), Some("sig-2"));
}

/// The deployed table was created with a 64 KiB ceiling, and SQLite cannot
/// alter a CHECK in place. Rebuild it on startup: every existing row survives,
/// and a signature the old bound refused is accepted afterwards. Until the
/// rebuild reaches a table, an oversized row is skipped rather than failing the
/// batch against the column it still has.
#[test]
fn the_signature_bound_widens_over_an_existing_table() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"widen");
    fixture
        .0
        .exec(
            "DROP TABLE gemini_thought_signatures;
             CREATE TABLE gemini_thought_signatures(
               scope TEXT NOT NULL CHECK(typeof(scope)='text' AND length(scope) BETWEEN 1 AND 66),
               tool_call_id TEXT NOT NULL CHECK(typeof(tool_call_id)='text' AND length(tool_call_id) BETWEEN 1 AND 1024),
               signature TEXT NOT NULL CHECK(typeof(signature)='text' AND length(signature) BETWEEN 1 AND 65536),
               digest TEXT NOT NULL CHECK(typeof(digest)='text' AND length(digest)=64),
               created_at INTEGER NOT NULL CHECK(typeof(created_at)='integer' AND created_at>=0),
               expires_at INTEGER NOT NULL CHECK(typeof(expires_at)='integer' AND expires_at>created_at),
               PRIMARY KEY(scope,tool_call_id));",
        )
        .unwrap();
    let small = BTreeMap::from([("call_small".to_string(), "sig-small".to_string())]);
    let big = "s".repeat(200_000);
    let oversized = BTreeMap::from([("call_big".to_string(), big.clone())]);
    let wanted = BTreeSet::from(["call_small".to_string(), "call_big".to_string()]);
    storage::remember(&fixture.0, Some(&scope), &small).unwrap();
    storage::remember(&fixture.0, Some(&scope), &oversized).unwrap();
    assert_eq!(
        storage::load(&fixture.0, Some(&scope), &wanted)
            .unwrap()
            .get("call_big"),
        None,
        "the old column bound still refuses it, without failing the batch"
    );

    storage::initialize(&fixture.0).unwrap();

    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(
        found.get("call_small").map(String::as_str),
        Some("sig-small"),
        "the rebuild must carry every existing row across"
    );
    storage::remember(&fixture.0, Some(&scope), &oversized).unwrap();
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_big"), Some(&big));

    // Every later startup runs this too: it must detect the widened bound and
    // leave the table, and its retention index, alone.
    storage::initialize(&fixture.0).unwrap();
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_big"), Some(&big));
    assert_eq!(
        found.get("call_small").map(String::as_str),
        Some("sig-small")
    );
    let connection = fixture.0.connect().unwrap();
    let mut index = connection
        .prepare(
            "SELECT 1 FROM sqlite_master WHERE type='index'
             AND name='gemini_thought_signatures_retention'",
        )
        .unwrap();
    assert_eq!(index.step().unwrap(), SQLITE_ROW, "retention index rebuilt");
}

/// A signature past the column's size bound cannot be stored, but the answer it
/// came with is already produced and paid for: keep the rows that fit and never
/// fail the completion over the ones that do not.
#[test]
fn an_oversized_signature_does_not_fail_the_batch() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"oversized");
    let entries = BTreeMap::from([
        ("call_big".to_string(), "s".repeat(2 * 1_024 * 1_024)),
        ("call_ok".to_string(), "sig-ok".to_string()),
    ]);
    storage::remember(&fixture.0, Some(&scope), &entries).unwrap();
    let wanted = BTreeSet::from(["call_big".to_string(), "call_ok".to_string()]);
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_ok").map(String::as_str), Some("sig-ok"));
    assert_eq!(found.get("call_big"), None);
}

/// Frames persist on [DONE], a terminal finish_reason or a completed Responses
/// envelope. A provider that closes a clean stream without any of those leaves
/// every signature it produced unwritten, so the caller's end-of-stream flush
/// is the only thing keeping them — without it the next turn has nothing to
/// replay and injection fails on a call the model really did sign.
#[test]
fn a_stream_without_a_terminal_marker_persists_on_flush() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"no-terminal");
    let wanted = BTreeSet::from(["call_z".to_string()]);
    let mut collector = Collector::new(true);
    collector
        .push(
            delta_frame(vec![signed_call("call_z", "sig-z")]).as_bytes(),
            &fixture.0,
            Some(&scope),
        )
        .unwrap();
    assert!(
        storage::load(&fixture.0, Some(&scope), &wanted)
            .unwrap()
            .is_empty()
    );
    collector.persist(&fixture.0, Some(&scope)).unwrap();
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_z").map(String::as_str), Some("sig-z"));
}
