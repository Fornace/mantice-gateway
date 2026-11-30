//! Gemini File API upload and batchGenerateContent submission.
use super::*;

pub(super) fn prepare_and_submit(
    state: &AppState,
    lease: &str,
    job: &mut store::Job,
    candidate: &Candidate,
    model: &str,
) -> BatchResult<()> {
    let config = candidate
        .provider
        .config
        .read()
        .expect("provider config lock")
        .clone();
    let client = client::Client::new(&config)?;
    let embeddings = required(&job.meta, "endpoint")? == "/v1/embeddings";
    let mut input = Vec::new();
    for line in store::lines(job)? {
        input.extend_from_slice(
            object([
                ("key", Json::string(required(line, "id")?)),
                (
                    "request",
                    line.get("wire").ok_or("native wire missing")?.clone(),
                ),
            ])
            .encode()
            .as_bytes(),
        );
        input.push(b'\n');
    }
    if embeddings {
        input = gemini_embeddings::input(store::lines(job)?)?;
        job.set("gemini_embeddings", Json::Bool(true))?;
    }
    let input_id = format!("file_{}_input", job.id);
    files::save(
        &state.db,
        required(&job.meta, "owner")?,
        &input_id,
        "gemini-input.jsonl",
        "batch_upstream",
        &input,
    )?;
    job.set("input_file", Json::string(input_id))?;
    store::save(&state.db, lease, job)?;
    let upload = client.upload(&input, &job.id)?;
    let name = upload
        .get("file")
        .and_then(|f| f.get("name"))
        .and_then(Json::as_str)
        .ok_or("Gemini upload omitted file.name")?;
    job.set("upstream_file", Json::string(name))?;
    // A committed submission intent precedes the billable POST. Never replay it.
    job.state = "submitting".into();
    job.set("submitted_at", Json::number(unix_seconds()))?;
    store::save(&state.db, lease, job)?;
    let response = client.submit(model, &job.id, name, embeddings)?;
    store::raw(state, job, "submission", &response)?;
    if (400..500).contains(&response.status) {
        job.state = "rejected".into();
    }
    store::save(&state.db, lease, job)?;
    client::check(&response)?;
    let value = Json::parse(&response.body)?;
    let name = required(&value, "name")?;
    job.upstream = name.into();
    job.state = "in_progress".into();
    job.set(
        "poll_after",
        Json::number(unix_seconds().saturating_add(15)),
    )?;
    store::save(&state.db, lease, job)
}
