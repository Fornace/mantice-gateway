use crate::*;

use super::SENTINEL;

const RED_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAACAAAAAgCAIAAAD8GO2jAAAAAXNSR0IArs4c6QAAAERlWElmTU0AKgAAAAgAAYdpAAQAAAABAAAAGgAAAAAAA6ABAAMAAAABAAEAAKACAAQAAAABAAAAIKADAAQAAAABAAAAIAAAAACshmLzAAAAPklEQVRIDe3SsQ0AIAwEscD+O8MIV6Uz9YlI1p83u+/ufj/jQAojQpQCGVgRohTIwIoQpUAGVoQoBTKwoiT6o8QBP7muU0QAAAAASUVORK5CYII=";

pub(super) fn body(model: &str, vision: bool) -> Json {
    let part = |text: &str| object([("type", Json::string("text")), ("text", Json::string(text))]);
    let instruction = if vision {
        format!(
            "The attached image is solid red. Reply with exactly {SENTINEL} only if you can see that; otherwise reply WRONG."
        )
    } else {
        format!("Reply with exactly {SENTINEL} and nothing else.")
    };
    let mut user = vec![part(&instruction)];
    if vision {
        user.push(object([
            ("type", Json::string("image_url")),
            (
                "image_url",
                object([(
                    "url",
                    Json::string(format!("data:image/png;base64,{RED_PNG}")),
                )]),
            ),
        ]));
    }
    object([
        ("model", Json::string(model)),
        (
            "messages",
            Json::Array(vec![
                object([
                    ("role", Json::string("system")),
                    (
                        "content",
                        Json::string("Follow the final user instruction exactly."),
                    ),
                ]),
                object([
                    ("role", Json::string("assistant")),
                    ("content", Json::Array(vec![part(SENTINEL)])),
                ]),
                object([
                    ("role", Json::string("user")),
                    ("content", Json::Array(user)),
                ]),
            ]),
        ),
        ("max_tokens", Json::number(256)),
        ("stream", Json::Bool(false)),
    ])
}

pub(crate) fn text(value: &Json) -> String {
    value
        .get("choices")
        .and_then(Json::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(provider_adapters::textual_content)
        .or_else(|| {
            value
                .get("output_text")
                .and_then(Json::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}
