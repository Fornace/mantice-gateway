//! Native Gemini embedding subrecords use the actual EmbedContent batch method.
use super::*;

pub(super) fn input(lines: &[Json]) -> BatchResult<Vec<u8>> {
    let mut input = Vec::new();
    for line in lines {
        let id = required(line, "id")?;
        let wire = line.get("wire").ok_or("native embedding wire missing")?;
        let requests = wire
            .get("requests")
            .and_then(Json::as_array)
            .unwrap_or(std::slice::from_ref(wire));
        for (index, request) in requests.iter().enumerate() {
            input.extend_from_slice(
                object([
                    (
                        "key",
                        Json::string(format!("{}:{index}", sha256_hex(id.as_bytes()))),
                    ),
                    ("request", request.clone()),
                ])
                .encode()
                .as_bytes(),
            );
            input.push(b'\n');
        }
    }
    Ok(input)
}

pub(super) fn settle(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    outputs: &[Json],
) -> BatchResult<()> {
    let lines = store::lines(job)?.to_vec();
    let mut by_key = BTreeMap::new();
    let mut responses = BTreeMap::new();
    let mut offset = 0;
    for (position, line) in lines.iter().enumerate() {
        let wire = line.get("wire").ok_or("embedding wire binding missing")?;
        let count = wire
            .get("requests")
            .and_then(Json::as_array)
            .map_or(1, <[Json]>::len);
        for index in 0..count {
            let key = format!("{}:{index}", sha256_hex(required(line, "id")?.as_bytes()));
            by_key.insert(key, (position, index));
            if let Some(output) = outputs.get(offset + index) {
                if output.get("key").is_none()
                    && output.get("metadata").and_then(|m| m.get("key")).is_none()
                {
                    responses.insert((position, index), output);
                }
            }
        }
        offset += count;
    }
    for output in outputs {
        if let Some(key) = output
            .get("key")
            .or_else(|| output.get("metadata").and_then(|m| m.get("key")))
            .and_then(Json::as_str)
        {
            let binding = *by_key
                .get(key)
                .ok_or("native embedding result has unknown key")?;
            if responses.insert(binding, output).is_some() {
                return Err("native embedding result repeats key".into());
            }
        }
    }
    for (position, line) in lines.iter().enumerate() {
        let id = required(line, "id")?;
        if !store::unfinished(&state.db, job, id)? {
            continue;
        }
        let wire = line.get("wire").ok_or("embedding wire binding missing")?;
        let count = wire
            .get("requests")
            .and_then(Json::as_array)
            .map_or(1, <[Json]>::len);
        let mut embeddings = Vec::new();
        let mut failure = None;
        for index in 0..count {
            let Some(output) = responses.get(&(position, index)) else {
                failure = Some("provider ended without this embedding subrecord".to_string());
                break;
            };
            if let Some(error) = output.get("error").filter(|e| **e != Json::Null) {
                failure = Some(error.encode());
                break;
            }
            let response = output.get("response").unwrap_or(output);
            let embedding = response
                .get("embedding")
                .ok_or("native embedding result lacks embedding")?;
            embeddings.push(embedding.clone());
        }
        if let Some(error) = failure {
            queue::finish(
                &state.db,
                lease,
                &job.batch,
                id,
                "failed",
                &error_line(id, "native_embedding_failed", &error),
            )?;
        } else {
            super::settle::settle_line(
                state,
                lease,
                job,
                line,
                &object([("embeddings", Json::Array(embeddings))]),
            )?;
        }
    }
    job.state = "finished".into();
    store::save(&state.db, lease, job)
}
