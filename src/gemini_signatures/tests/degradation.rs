//! Every path here used to answer a bookkeeping problem by withholding a
//! completion the model had already produced, or by refusing to start at all.
use super::*;

const FAR_FUTURE: i64 = 4_102_444_800;

fn assistant(calls: Vec<Json>) -> Json {
    object([
        ("role", Json::string("assistant")),
        ("content", Json::Null),
        ("tool_calls", Json::Array(calls)),
    ])
}

fn conversation(messages: Vec<Json>) -> Json {
    let mut all = vec![object([
        ("role", Json::string("user")),
        ("content", Json::string("hi")),
    ])];
    all.extend(messages);
    object([("messages", Json::Array(all))])
}

/// Read back the way every later reader does, so a residue this gateway chose
/// to ignore still shows up here as the `Err` it would be downstream.
fn carried(request: &Json, message: usize, index: usize) -> Result<Option<String>, String> {
    let call = request
        .get("messages")
        .and_then(Json::as_array)
        .and_then(|messages| messages.get(message))
        .and_then(|message| message.get("tool_calls"))
        .and_then(Json::as_array)
        .and_then(|calls| calls.get(index))
        .expect("tool call");
    call_signature(call).map(|signature| signature.map(str::to_string))
}

fn injected(request: &Json, message: usize) -> Option<String> {
    carried(request, message, 0).expect("readable signature")
}

fn bare_call(id: &str) -> Json {
    object([("id", Json::string(id)), ("type", Json::string("function"))])
}

fn unchecked_table(fixture: &Fixture) {
    fixture
        .0
        .exec(
            "DROP TABLE gemini_thought_signatures;
             CREATE TABLE gemini_thought_signatures(
               scope TEXT NOT NULL, tool_call_id TEXT NOT NULL, signature TEXT NOT NULL,
               digest TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL,
               PRIMARY KEY(scope,tool_call_id));",
        )
        .unwrap();
}

fn insert_row(fixture: &Fixture, scope: &str, id: &str, signature: &str, digest: &str) {
    fixture
        .0
        .exec(&format!(
            "INSERT INTO gemini_thought_signatures(scope,tool_call_id,signature,digest,created_at,expires_at)
             VALUES('s:{scope}','{id}','{signature}','{digest}',1,{FAR_FUTURE})"
        ))
        .unwrap();
}

/// `initialize` propagates out of `Database::new`, so one unreadable row in an
/// auxiliary cache table used to refuse to start the entire gateway — for every
/// model, not only Gemini. Quarantine the row and serve.
#[test]
fn a_malformed_row_is_quarantined_instead_of_refusing_startup() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"quarantine-bounds");
    let ok = sha256_hex(b"sig-ok");
    unchecked_table(&fixture);
    insert_row(&fixture, &scope, "call_ok", "sig-ok", &ok);
    insert_row(&fixture, &scope, "call_malformed", "sig-y", "short");

    storage::initialize(&fixture.0).unwrap();

    let wanted = BTreeSet::from(["call_ok".to_string(), "call_malformed".to_string()]);
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_ok").map(String::as_str), Some("sig-ok"));
    assert_eq!(found.get("call_malformed"), None);
}

/// A signature that disagrees with its own digest must not be replayed, and
/// deleting it is what failing closed means for a cache row. Refusing startup
/// failed closed on every other row, and on every other model, as well.
#[test]
fn a_forged_digest_is_quarantined_instead_of_refusing_startup() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"quarantine-digest");
    let (ok, forged) = (sha256_hex(b"sig-ok"), sha256_hex(b"other"));
    unchecked_table(&fixture);
    insert_row(&fixture, &scope, "call_ok", "sig-ok", &ok);
    insert_row(&fixture, &scope, "call_forged", "sig-x", &forged);

    storage::initialize(&fixture.0).unwrap();

    let wanted = BTreeSet::from(["call_ok".to_string(), "call_forged".to_string()]);
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_ok").map(String::as_str), Some("sig-ok"));
    assert_eq!(found.get("call_forged"), None);
}

/// `ApiPrincipal::Administrator` (every browser session), `::Internal` and
/// `::Anonymous` all carry no token hash, so `resolve_signature_scope` yields
/// None for them. Persistence is simply unavailable there; it cost them the
/// completion instead, on the very first Gemini tool call.
#[test]
fn an_unscoped_caller_loses_persistence_not_the_completion() {
    let fixture = Fixture::new();
    let entries = BTreeMap::from([("call_a".to_string(), "sig-a".to_string())]);
    storage::remember(&fixture.0, None, &entries).unwrap();
    let found = storage::load(&fixture.0, None, &BTreeSet::from(["call_a".to_string()])).unwrap();
    assert!(found.is_empty(), "no scope means no rows, not a failure");
}

/// History older than durable capture, or than the 72-hour window, has no row
/// to restore and Google requires the first call of the current turn to carry a
/// signature. Google's own answer is `skip_thought_signature_validator`,
/// honoured by both Vertex and the Gemini API. Refusing cost the caller that
/// turn and every turn after it, permanently.
#[test]
fn an_unrestorable_first_call_replays_on_the_transfer_marker() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"expired");
    let mut request = conversation(vec![assistant(vec![bare_call("call_gone")])]);
    assert_eq!(
        inject_openai(&fixture.0, Some(&scope), &mut request).unwrap(),
        1
    );
    assert_eq!(injected(&request, 1).as_deref(), Some(HANDOFF));
}

/// A client may park anything under these keys, and a conflicting pair is the
/// client disagreeing with itself. Neither is a reason to lose the turn: the
/// stored row is the gateway's own record and answers for the call.
#[test]
fn unreadable_client_signatures_defer_to_the_stored_row() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"unreadable-client");
    let entries = BTreeMap::from([
        ("call_m".to_string(), "sig-m".to_string()),
        ("call_c".to_string(), "sig-c".to_string()),
    ]);
    storage::remember(&fixture.0, Some(&scope), &entries).unwrap();
    let contradictory = |id: &str| {
        object([
            ("id", Json::string(id)),
            ("thought_signature", Json::string("carried-one")),
            (
                "extra_content",
                object([(
                    "google",
                    object([("thought_signature", Json::string("carried-other"))]),
                )]),
            ),
        ])
    };
    let mut request = conversation(vec![
        assistant(vec![
            object([
                ("id", Json::string("call_m")),
                ("extra_content", Json::string("not-an-object")),
            ]),
            // A sibling call, so not one Google requires a signature for, and
            // with no row of its own: the injector passes over it entirely.
            contradictory("call_sibling"),
        ]),
        assistant(vec![contradictory("call_c")]),
    ]);
    assert_eq!(
        inject_openai(&fixture.0, Some(&scope), &mut request).unwrap(),
        2
    );
    assert_eq!(injected(&request, 1).as_deref(), Some("sig-m"));
    assert_eq!(injected(&request, 2).as_deref(), Some("sig-c"));
    assert_eq!(
        carried(&request, 1, 1),
        Ok(None),
        "a residue we ignore must not fail the wire builder either"
    );
}

/// Gemini closed a first tool call without signing it. The answer is already
/// produced and paid for: record nothing, and never the handoff marker, which
/// would assert a provenance this call does not have.
#[test]
fn an_unsigned_gemini_first_call_still_delivers() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"unsigned-first");
    let stream = format!("{}data: [DONE]\n\n", delta_frame(vec![bare_call("call_u")]));
    Collector::new(true)
        .push(stream.as_bytes(), &fixture.0, Some(&scope))
        .unwrap();
    let found =
        storage::load(&fixture.0, Some(&scope), &BTreeSet::from(["call_u".into()])).unwrap();
    assert!(found.is_empty());
}

/// One slot, two signatures: nothing tells us which call each belongs to, and a
/// signature bound to the wrong call is the one outcome worse than no row.
/// Skip the slot — do not skip the completion.
#[test]
fn conflicting_streamed_signatures_skip_the_slot() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"conflicting-stream");
    let stream = format!(
        "{}{}data: [DONE]\n\n",
        delta_frame(vec![signed_call("call_c", "sig-1")]),
        delta_frame(vec![signed_call("call_c", "sig-2")]),
    );
    Collector::new(true)
        .push(stream.as_bytes(), &fixture.0, Some(&scope))
        .unwrap();
    let found =
        storage::load(&fixture.0, Some(&scope), &BTreeSet::from(["call_c".into()])).unwrap();
    assert!(found.is_empty());
}

/// Whether a frame makes the completion invalid belongs to the response
/// validator. This collector only observes, so bytes it cannot decode and a
/// `data:` line that is not JSON are frames it does not harvest — never frames
/// that stop the stream reaching the client.
#[test]
fn an_unreadable_frame_never_withholds_the_stream() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"unreadable-frame");
    let mut stream = b"data: {\"choices\":\"\xff\xfe\"}\n\ndata: not-json\n\n".to_vec();
    stream.extend_from_slice(delta_frame(vec![signed_call("call_g", "sig-g")]).as_bytes());
    stream.extend_from_slice(b"data: [DONE]\n\n");
    Collector::new(true)
        .push(&stream, &fixture.0, Some(&scope))
        .unwrap();
    let found =
        storage::load(&fixture.0, Some(&scope), &BTreeSet::from(["call_g".into()])).unwrap();
    assert_eq!(found.get("call_g").map(String::as_str), Some("sig-g"));
}

/// A Responses function call we cannot address records nothing, exactly as an
/// unattributable streamed slot does.
#[test]
fn a_responses_item_without_a_call_id_is_skipped() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"no-call-id");
    let body = object([
        ("type", Json::string("response.output_item.done")),
        ("output_index", Json::number(0u64)),
        ("item", object([("type", Json::string("function_call"))])),
    ]);
    harvest_json(&fixture.0, Some(&scope), &body, true).unwrap();
}

/// A native signature that is not a usable string is not a signature. The
/// buffered completion it arrived with is still whole.
#[test]
fn an_unreadable_native_signature_still_delivers() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"native-unreadable");
    let body = object([(
        "candidates",
        Json::Array(vec![object([(
            "content",
            object([(
                "parts",
                Json::Array(vec![object([
                    ("thoughtSignature", Json::number(7)),
                    ("functionCall", object([("name", Json::string("bash"))])),
                ])]),
            )]),
        )])]),
    )]);
    let mut response = CurlResponse {
        status: 200,
        content_type: "application/json".into(),
        retry_after: None,
        wire: None,
        body: body.encode().into_bytes(),
    };
    harvest_response(&fixture.0, Some(&scope), &mut response, true).unwrap();
}

/// A stored row that disagrees with what the model just signed is stale or
/// corrupt, and the newest observation is the one the client will replay next.
#[test]
fn a_conflicting_stored_row_is_replaced() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"stale-row");
    let wanted = BTreeSet::from(["call_a".to_string()]);
    for signature in ["sig-1", "sig-2"] {
        let entries = BTreeMap::from([("call_a".to_string(), signature.to_string())]);
        storage::remember(&fixture.0, Some(&scope), &entries).unwrap();
    }
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_a").map(String::as_str), Some("sig-2"));
}

/// A row that fails its own digest must never be replayed. Skipping it costs
/// that one call its trace; failing stranded the whole conversation on one bad
/// row until somebody repaired the table by hand.
#[test]
fn a_corrupt_row_never_strands_the_scope() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"corrupt-read");
    let entries = BTreeMap::from([("call_ok".to_string(), "sig-ok".to_string())]);
    storage::remember(&fixture.0, Some(&scope), &entries).unwrap();
    let forged = sha256_hex(b"other");
    insert_row(&fixture, &scope, "call_bad", "sig-bad", &forged);
    let wanted = BTreeSet::from(["call_ok".to_string(), "call_bad".to_string()]);
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_ok").map(String::as_str), Some("sig-ok"));
    assert_eq!(found.get("call_bad"), None);
}

/// A full table used to answer by withholding the completion that had just
/// filled it, and rolling its whole batch back. Evict instead: markers first,
/// whatever their age, then real signatures oldest first.
#[test]
fn a_full_table_evicts_instead_of_withholding() {
    let fixture = Fixture::new();
    let scope = sha256_hex(b"capacity");
    let real = sha256_hex(b"sig-old");
    let marker = sha256_hex(HANDOFF.as_bytes());
    fixture
        .0
        .exec(&format!(
            "INSERT INTO gemini_thought_signatures(scope,tool_call_id,signature,digest,created_at,expires_at)
             SELECT 's:{scope}','call_'||value,'sig-old','{real}',value,{FAR_FUTURE}
             FROM (WITH RECURSIVE counter(value) AS
                     (SELECT 1 UNION ALL SELECT value+1 FROM counter WHERE value<65600)
                   SELECT value FROM counter);
             INSERT INTO gemini_thought_signatures(scope,tool_call_id,signature,digest,created_at,expires_at)
             VALUES('s:{scope}','call_marker','{HANDOFF}','{marker}',99999999,{FAR_FUTURE});"
        ))
        .unwrap();
    let entries = BTreeMap::from([("call_new".to_string(), "sig-new".to_string())]);
    storage::remember(&fixture.0, Some(&scope), &entries).unwrap();

    let wanted = BTreeSet::from([
        "call_new".to_string(),
        "call_marker".to_string(),
        "call_1".to_string(),
        "call_65600".to_string(),
    ]);
    let found = storage::load(&fixture.0, Some(&scope), &wanted).unwrap();
    assert_eq!(found.get("call_new").map(String::as_str), Some("sig-new"));
    assert_eq!(found.get("call_marker"), None, "markers go first");
    assert_eq!(found.get("call_1"), None, "then real rows, oldest first");
    assert_eq!(found.get("call_65600").map(String::as_str), Some("sig-old"));
}
