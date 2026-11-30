use crate::*;

use super::CHAT_SENTINEL;

const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAAXNSR0IArs4c6QAAAERlWElmTU0AKgAAAAgAAYdpAAQAAAABAAAAGgAAAAAAA6ABAAMAAAABAAEAAKACAAQAAAABAAAAIKADAAQAAAABAAAAIAAAAACshmLzAAAAPklEQVRIDe3SsQ0AIAwEscD+O8MIV6Uz9YlI1p83u+/ufj/jQAojQpQCGVgRohTIwIoQpUAGVoQoBTKwoiT6o8QBP7muU0QAAAAASUVORK5CYII=";

fn text_part(text: &str) -> Json {
    object([("type", Json::string("text")), ("text", Json::string(text))])
}

fn chat_body(model: &str, vision: bool) -> Json {
    let user_content = if vision {
        Json::Array(vec![
            text_part("Name the dominant color in the image. Include the word red."),
            object([
                ("type", Json::string("image_url")),
                (
                    "image_url",
                    object([(
                        "url",
                        Json::string(format!("data:image/png;base64,{RED_PNG}")),
                    )]),
                ),
            ]),
        ])
    } else {
        Json::Array(vec![text_part(&format!(
            "Reply with exactly {CHAT_SENTINEL} and nothing else."
        ))])
    };
    object([
        ("model", Json::string(model)),
        (
            "messages",
            Json::Array(vec![
                object([
                    ("role", Json::string("assistant")),
                    ("content", Json::Array(vec![text_part(CHAT_SENTINEL)])),
                ]),
                object([("role", Json::string("user")), ("content", user_content)]),
            ]),
        ),
        // Reasoning is charged against the completion budget too. A 256-token
        // probe truncated Spark max before any answer and falsely marked it bad.
        ("max_tokens", Json::number(4_096)),
        ("stream", Json::Bool(false)),
    ])
}

pub(super) fn probe_payload(mode: &str, vision: bool, model: &str) -> (ClientShape, Json) {
    match mode {
        "embedding" => (
            ClientShape::Embeddings,
            object([
                ("model", Json::string(model)),
                ("input", Json::string("mantice provider probe")),
            ]),
        ),
        "image" => (
            ClientShape::ImageGeneration,
            object([
                ("model", Json::string(model)),
                (
                    "prompt",
                    Json::string("A single solid black square centered on white. No text."),
                ),
                ("n", Json::number(1)),
                ("response_format", Json::string("b64_json")),
            ]),
        ),
        "video" => (
            ClientShape::VideoGeneration,
            object([
                ("model", Json::string(model)),
                (
                    "prompt",
                    Json::string("A black dot moving slowly on white."),
                ),
                ("resolution", Json::string("768P")),
                ("aspect_ratio", Json::string("16:9")),
                ("duration", Json::number(5)),
            ]),
        ),
        "audio" | "speech" => (
            ClientShape::AudioSpeech,
            object([
                ("model", Json::string(model)),
                ("input", Json::string("Mantice provider audio probe.")),
                ("voice", Json::string(model)),
                ("response_format", Json::string("mp3")),
            ]),
        ),
        _ => (ClientShape::OpenAiChat, chat_body(model, vision)),
    }
}
