//! Split by the responsibility each group verifies: tools and tool pairing,
//! content part translation, conversation shape, and the live wire check.
use super::*;

mod content;
mod conversation;
mod live_cache;
mod tools;

fn openai_message(role: &str, content: Json) -> Json {
    object([("role", Json::string(role)), ("content", content)])
}

fn request(body: Json) -> Result<Json, String> {
    anthropic_chat_request("claude-test", &body, 64)
}

fn tool_call(id: &str, name: &str, arguments: &str) -> Json {
    object([
        ("id", Json::string(id)),
        ("type", Json::string("function")),
        (
            "function",
            object([
                ("name", Json::string(name)),
                ("arguments", Json::string(arguments)),
            ]),
        ),
    ])
}
