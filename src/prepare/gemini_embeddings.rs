use crate::*;

// OpenAI embeddings contract over Gemini :embedContent / :batchEmbedContents.
//
// Gemini's native embedding API differs from the OpenAI contract in three ways
// the gateway must absorb: input arrives as a string or an array of strings,
// the dimension is `outputDimensionality` rather than `dimensions`, and the
// response nests vectors under `embedding.values` (single) or `embeddings[]`
// (batch) instead of `data[].embedding`. Without this translation the gateway
// sent an empty content part for every array input and returned Google's
// response shape to OpenAI clients.

const MAX_BATCH: usize = 100;

fn input_texts(input: &Json) -> Result<Vec<String>, String> {
    match input {
        Json::String(text) => Ok(vec![text.clone()]),
        Json::Array(values) => {
            let mut texts = Vec::with_capacity(values.len());
            for value in values {
                let text = match value {
                    Json::String(text) => text.clone(),
                    Json::Object(_) => value
                        .get("text")
                        .and_then(Json::as_str)
                        .or_else(|| value.get("content").and_then(Json::as_str))
                        .ok_or_else(|| "embeddings input object lacks text".to_string())?
                        .to_string(),
                    _ => return Err("embeddings input entries must be strings".to_string()),
                };
                texts.push(text);
            }
            Ok(texts)
        }
        Json::Null => Err("embeddings request has no input".to_string()),
        _ => Err("embeddings input must be a string or array of strings".to_string()),
    }
}

fn task_type(body: &Json) -> &'static str {
    let requested = body
        .get("taskType")
        .or_else(|| body.get("task_type"))
        .and_then(Json::as_str)
        .unwrap_or("");
    match requested {
        "RETRIEVAL_QUERY" => "RETRIEVAL_QUERY",
        "SEMANTIC_SIMILARITY" => "SEMANTIC_SIMILARITY",
        "CLASSIFICATION" => "CLASSIFICATION",
        "CLUSTERING" => "CLUSTERING",
        "QUESTION_ANSWERING" => "QUESTION_ANSWERING",
        "FACT_VERIFICATION" => "FACT_VERIFICATION",
        "CODE_RETRIEVAL_QUERY" => "CODE_RETRIEVAL_QUERY",
        _ => "RETRIEVAL_DOCUMENT",
    }
}

fn output_dimensionality(body: &Json) -> Option<Json> {
    let value = body
        .get("dimensions")
        .or_else(|| body.get("outputDimensionality"))?;
    let dimension = value.as_u64()?;
    if dimension == 0 {
        return None;
    }
    Some(Json::number(dimension))
}

fn request_object(model: &str, text: &str, task: &str, dimension: Option<Json>) -> Json {
    let mut fields = vec![
        ("model".to_string(), Json::string(format!("models/{model}"))),
        (
            "content".to_string(),
            object([(
                "parts",
                Json::Array(vec![object([("text", Json::string(text.to_string()))])]),
            )]),
        ),
        ("taskType".to_string(), Json::string(task.to_string())),
    ];
    if let Some(dimension) = dimension {
        fields.push(("outputDimensionality".to_string(), dimension));
    }
    object(fields)
}

pub(crate) fn prepare(
    config: &ProviderConfig,
    model: &str,
    body: &Json,
) -> Result<PreparedRequest, String> {
    let base_url = resolved_provider_base_url(config)?;
    let texts = input_texts(body.get("input").unwrap_or(&Json::Null))?;
    if texts.is_empty() {
        return Err("embeddings request has empty input".to_string());
    }
    if texts.len() > MAX_BATCH && !batches::context::current().is_some_and(|scope| scope.prefer) {
        return Err(format!(
            "gemini embeddings batch limit {MAX_BATCH}; got {}",
            texts.len()
        ));
    }
    let task = task_type(body);
    let dimension = output_dimensionality(body);
    let (path, payload) = if texts.len() == 1 {
        (
            format!(
                "{}/v1beta/models/{}:embedContent",
                base_url.trim_end_matches('/'),
                url_encode(model)
            ),
            request_object(model, &texts[0], task, dimension),
        )
    } else {
        let requests = texts
            .iter()
            .map(|text| request_object(model, text, task, dimension.clone()))
            .collect();
        (
            format!(
                "{}/v1beta/models/{}:batchEmbedContents",
                base_url.trim_end_matches('/'),
                url_encode(model)
            ),
            object([("requests", Json::Array(requests))]),
        )
    };
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    apply_provider_auth(config, &mut headers)?;
    Ok(PreparedRequest {
        url: path,
        method: "POST".to_string(),
        headers,
        body: payload.encode().into_bytes(),
        direct: true,
        legacy_completion_chat_adapter: false,
        provider_shape: "gemini-embeddings".to_string(),
        adapter: None,
    })
}

// Google response shape -> OpenAI embeddings shape. Single responses nest one
// vector under `embedding.values`; batch responses return `embeddings[]` in
// request order.
pub(crate) fn openai_response(parsed: &Json, model: &str) -> Result<Json, String> {
    let rows = parsed
        .get("embeddings")
        .and_then(Json::as_array)
        .map(|rows| {
            rows.iter()
                .map(|row| {
                    row.get("values")
                        .and_then(Json::as_array)
                        .map(|values| values.to_vec())
                        .unwrap_or_default()
                })
                .collect::<Vec<_>>()
        });
    let vectors = match rows {
        Some(vectors) => vectors,
        None => match parsed
            .get("embedding")
            .and_then(|e| e.get("values"))
            .and_then(Json::as_array)
        {
            Some(values) => vec![values.to_vec()],
            None => {
                return Err("gemini embeddings response has no embedding values".to_string());
            }
        },
    };
    let data = vectors
        .into_iter()
        .enumerate()
        .map(|(index, values)| {
            object([
                ("object", Json::string("embedding")),
                ("index", Json::number(index)),
                ("embedding", Json::Array(values)),
            ])
        })
        .collect::<Vec<_>>();
    Ok(object([
        ("object", Json::string("list")),
        ("model", Json::string(model.to_string())),
        ("data", Json::Array(data)),
    ]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_accepts_string_array_and_text_objects() {
        assert_eq!(input_texts(&Json::string("a")), Ok(vec!["a".to_string()]));
        assert_eq!(
            input_texts(&Json::Array(vec![
                Json::string("a"),
                object([("text", Json::string("b"))]),
                object([("content", Json::string("c"))]),
            ])),
            Ok(vec!["a".to_string(), "b".to_string(), "c".to_string()])
        );
        assert!(input_texts(&Json::Null).is_err());
        assert!(input_texts(&Json::Bool(false)).is_err());
    }

    #[test]
    fn task_type_defaults_to_retrieval_document() {
        assert_eq!(task_type(&Json::Null), "RETRIEVAL_DOCUMENT");
        let query = object([("taskType", Json::string("RETRIEVAL_QUERY"))]);
        assert_eq!(task_type(&query), "RETRIEVAL_QUERY");
        let snake = object([("task_type", Json::string("CLASSIFICATION"))]);
        assert_eq!(task_type(&snake), "CLASSIFICATION");
        let junk = object([("taskType", Json::string("DROP TABLE"))]);
        assert_eq!(task_type(&junk), "RETRIEVAL_DOCUMENT");
    }

    #[test]
    fn response_normalizes_single_and_batch_shapes() {
        let single = Json::parse(b"{\"embedding\":{\"values\":[0.1,0.2]}}").unwrap();
        let out = openai_response(&single, "gemini-embedding-001").unwrap();
        assert_eq!(
            out.get("data")
                .and_then(Json::as_array)
                .and_then(|rows| rows.first())
                .and_then(|row| row.get("embedding"))
                .and_then(Json::as_array)
                .map(|v| v.len()),
            Some(2)
        );
        assert_eq!(
            out.get("data")
                .and_then(Json::as_array)
                .and_then(|rows| rows.first())
                .and_then(|row| row.get("index"))
                .and_then(Json::as_u64),
            Some(0)
        );

        let batch =
            Json::parse(b"{\"embeddings\":[{\"values\":[0.3]},{\"values\":[0.4,0.5]}]}").unwrap();
        let out = openai_response(&batch, "m").unwrap();
        let rows = out.get("data").and_then(Json::as_array).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(
            rows.get(1)
                .and_then(|row| row.get("index"))
                .and_then(Json::as_u64),
            Some(1)
        );

        let broken = Json::parse(b"{}").unwrap();
        assert!(openai_response(&broken, "m").is_err());
    }
}
