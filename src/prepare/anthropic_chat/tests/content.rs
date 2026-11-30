//! OpenAI content part translation: text, images, and the reject-never-drop
//! rule for unknown part types.
use super::*;

#[test]
fn unknown_content_parts_are_rejected_never_dropped() {
    let body = object([(
        "messages",
        Json::Array(vec![openai_message(
            "user",
            Json::Array(vec![
                object([("type", Json::string("text")), ("text", Json::string("hi"))]),
                object([("type", Json::string("audio")), ("data", Json::string("x"))]),
            ]),
        )]),
    )]);
    assert!(request(body).is_err());
}

#[test]
fn image_parts_translate_to_source_blocks() {
    let body = object([(
        "messages",
        Json::Array(vec![openai_message(
            "user",
            Json::Array(vec![
                object([
                    ("type", Json::string("text")),
                    ("text", Json::string("see")),
                ]),
                object([
                    ("type", Json::string("image_url")),
                    (
                        "image_url",
                        object([("url", Json::string("data:image/png;base64,AAAA"))]),
                    ),
                ]),
                object([
                    ("type", Json::string("image_url")),
                    (
                        "image_url",
                        object([("url", Json::string("https://example.test/i.png"))]),
                    ),
                ]),
            ]),
        )]),
    )]);
    let wire = request(body).unwrap();
    let blocks = wire.get("messages").and_then(Json::as_array).unwrap()[0]
        .get("content")
        .and_then(Json::as_array)
        .unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(
        blocks[1]
            .get("source")
            .unwrap()
            .get("type")
            .and_then(Json::as_str),
        Some("base64")
    );
    assert_eq!(
        blocks[2]
            .get("source")
            .unwrap()
            .get("url")
            .and_then(Json::as_str),
        Some("https://example.test/i.png")
    );
}
