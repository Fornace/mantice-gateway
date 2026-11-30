use crate::*;

pub(super) fn body(mode: &str, model: &str) -> Result<(ClientShape, Json), String> {
    match mode {
        "embedding" => Ok((
            ClientShape::Embeddings,
            object([
                ("model", Json::string(model)),
                ("input", Json::string("mantice adapter probe")),
            ]),
        )),
        "image" => Ok((
            ClientShape::ImageGeneration,
            object([
                ("model", Json::string(model)),
                (
                    "prompt",
                    Json::string("A small solid black square on white."),
                ),
                ("n", Json::number(1)),
                ("response_format", Json::string("b64_json")),
            ]),
        )),
        "video" => Ok((
            ClientShape::VideoGeneration,
            object([
                ("model", Json::string(model)),
                ("prompt", Json::string("A black dot moves slowly on white.")),
                ("resolution", Json::string("768P")),
                ("aspect_ratio", Json::string("16:9")),
                ("duration", Json::number(5)),
            ]),
        )),
        "audio" | "speech" => Ok((
            ClientShape::AudioSpeech,
            object([
                ("model", Json::string(model)),
                ("input", Json::string("Mantice adapter audio probe.")),
                ("voice", Json::string(model)),
                ("response_format", Json::string("mp3")),
            ]),
        )),
        value => Err(format!(
            "no runtime probe is registered for model mode {value}"
        )),
    }
}
