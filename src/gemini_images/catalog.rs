use super::*;

/// Parent catalog integration can merge this contract for an exact known ID.
/// Unknown IDs return null, never a speculative family capability.
pub(crate) fn catalog_fields(model: &str) -> Json {
    let Ok(model) = contract::Model::for_id(model) else {
        return Json::Null;
    };
    let mut parameters = options::PARAMETERS.to_vec();
    if model != contract::Model::NanoBanana21 {
        parameters.retain(|p| !matches!(*p, "max_output_tokens" | "max_input_tokens"));
    }
    if !model.levels().is_empty() {
        parameters.push("reasoning_effort");
    }
    let ratios: Vec<_> = contract::DIMENSIONS
        .iter()
        .filter(|(ratio, _, _)| model.supports_ratio(ratio))
        .map(|(ratio, _, _)| *ratio)
        .collect();
    object([
        ("supported_parameters", strings(&parameters)),
        ("sizes", strings(model.sizes())),
        ("size_auto", Json::Bool(true)),
        (
            "size_dimensions",
            Json::Array(
                contract::DIMENSIONS
                    .iter()
                    .filter(|(ratio, _, _)| model.supports_ratio(ratio))
                    .flat_map(|(ratio, width, height)| {
                        [("1K", 1), ("2K", 2), ("4K", 4)]
                            .into_iter()
                            .map(move |(tier, factor)| {
                                object([
                                    (
                                        "size",
                                        Json::string(format!(
                                            "{}x{}",
                                            width * factor,
                                            height * factor
                                        )),
                                    ),
                                    ("aspect_ratio", Json::string(*ratio)),
                                    ("image_size", Json::string(tier)),
                                ])
                            })
                    })
                    .collect(),
            ),
        ),
        ("aspect_ratios", strings(&ratios)),
        ("reasoning_efforts", strings(model.levels())),
        (
            "thinking_fields",
            strings(if model.levels().is_empty() {
                &["includeThoughts"]
            } else {
                &["includeThoughts", "thinkingLevel"]
            }),
        ),
        ("output_formats", strings(&["jpeg"])),
        ("response_formats", strings(&["b64_json"])),
        ("n", Json::Array(vec![Json::number(1)])),
        ("image_count_guaranteed", Json::Bool(false)),
        ("max_reference_images", Json::number(14)),
        ("reference_mime_types", strings(contract::REFERENCE_MIMES)),
        ("reference_input", strings(&["multipart", "data_url"])),
        ("image_edit", Json::Bool(true)),
        ("min_edit_reference_images", Json::number(1)),
        ("mask", Json::Bool(false)),
    ])
}

fn strings(values: &[&str]) -> Json {
    Json::Array(values.iter().map(|value| Json::string(*value)).collect())
}
