use super::*;

const PREFIX: &str = "resp_mantice_job1_";

pub(super) fn is_handle(id: &str) -> bool {
    id.starts_with(PREFIX)
}

struct Record {
    proposal: context::Reference,
    locator: String,
    state: String,
}

/// Resolve a submission handle locally before permitting any provider I/O.
/// The caller still needs a valid live credential; the handle is not a bearer
/// credential and cannot bypass ownership, revocation or account pinning.
pub(super) fn resolve(
    db: &Database,
    key: &LocatorKey,
    id: &str,
    owner: &ApiPrincipal,
) -> Result<context::Reference, HttpResponse> {
    let mut record = load(db, key, id, owner)?;
    if record.state == "identity_pending" {
        // This is local index/ownership recovery only, never a provider retry.
        let _ = acceptance::resolve(db, record.proposal.clone(), key);
        record = load(db, key, id, owner)?;
    }
    if record.state == "identity_pending" {
        let mut response = HttpResponse::json(
            503,
            object([(
                "error",
                object([
                    ("type", Json::string("gateway_error")),
                    ("code", Json::string("response_identity_pending")),
                    (
                        "message",
                        Json::string(
                            "submission retained; retry retrieval of this submission ID, not creation",
                        ),
                    ),
                    ("retryable", Json::Bool(true)),
                    ("recovery", Json::string("retrieve_submission")),
                    ("submission_id", Json::string(id)),
                ]),
            )]),
        );
        response.headers.push(("Retry-After".into(), "1".into()));
        return Err(response);
    }
    if record.state == "resource_conflict" {
        return Err(stopped("submission resource ownership conflict"));
    }
    let binding = key
        .decode(&record.locator, owner)
        .filter(|binding| {
            binding.upstream_id == record.proposal.binding.upstream_id
                && binding.transport_fingerprint == record.proposal.binding.transport_fingerprint
                && key.same_owner(&record.locator, &record.proposal.locator)
        })
        .ok_or_else(|| stopped("submission has no resolved resource owner"))?;
    if !identity::retained(db, &binding, &record.locator)
        .map_err(|_| HttpResponse::error(503, "Responses ownership storage is unavailable"))?
    {
        return Err(HttpResponse::error(404, "response not found"));
    }
    check_policy(db, &binding.job_id)?;
    Ok(context::Reference {
        binding,
        locator: record.locator,
    })
}

fn load(
    db: &Database,
    key: &LocatorKey,
    id: &str,
    owner: &ApiPrincipal,
) -> Result<Record, HttpResponse> {
    let missing = || HttpResponse::error(404, "response not found");
    let storage = |_| HttpResponse::error(503, "Responses submission storage is unavailable");
    let (job_id, signature) = id
        .strip_prefix(PREFIX)
        .and_then(|value| value.split_once('_'))
        .ok_or_else(missing)?;
    if job_id.len() != 48
        || signature.len() != 64
        || !job_id.bytes().all(|b| b.is_ascii_hexdigit())
        || !signature.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(missing());
    }
    let connection = db.connect().map_err(storage)?;
    let mut row = connection
        .prepare(
            "SELECT state,locator,proposed_locator,upstream_id,resource_fingerprint
         FROM response_job_accounts WHERE job_id=?",
        )
        .map_err(storage)?;
    row.bind_text(1, job_id).map_err(storage)?;
    if row.step().map_err(storage)? != SQLITE_ROW {
        return Err(missing());
    }
    let binding = key
        .decode(&row.text(2), owner)
        .filter(|binding| {
            binding.job_id == job_id
                && binding.upstream_id == row.text(3)
                && binding.transport_fingerprint == row.text(4)
        })
        .ok_or_else(missing)?;
    let proposal = context::Reference {
        binding,
        locator: row.text(2),
    };
    if !constant_time_eq(id, &key.submission_handle(&proposal)) {
        return Err(missing());
    }
    check_policy(db, job_id)?;
    Ok(Record {
        proposal,
        locator: row.text(1),
        state: row.text(0),
    })
}

fn stopped(message: &str) -> HttpResponse {
    let mut response = HttpResponse::json(
        409,
        object([(
            "error",
            object([
                ("type", Json::string("gateway_error")),
                ("code", Json::string("response_recovery_blocked")),
                ("message", Json::string(message)),
                ("retryable", Json::Bool(false)),
            ]),
        )]),
    );
    response
        .headers
        .push(("x-should-retry".into(), "false".into()));
    response
}

fn check_policy(db: &Database, job_id: &str) -> Result<(), HttpResponse> {
    let blocked = (|| -> Result<bool, String> {
        let connection = db.connect()?;
        let mut row = connection.prepare(
            "SELECT 1 FROM response_job_recovery WHERE job_id=? AND state='blocked' AND last_code='policy_refusal'",
        )?;
        row.bind_text(1, job_id)?;
        Ok(row.step()? == SQLITE_ROW)
    })().map_err(|_| HttpResponse::error(503, "Responses recovery state is unavailable"))?;
    if blocked {
        Err(stopped(
            "submission recovery stopped after a recorded provider safety refusal",
        ))
    } else {
        Ok(())
    }
}
