use super::*;

pub(crate) enum PreparationError {
    Invalid(String),
    Capacity,
    Storage,
    Quota(TokenAdmissionError),
    Reference(HttpResponse),
}

impl From<String> for PreparationError {
    fn from(value: String) -> Self {
        Self::Invalid(value)
    }
}

impl From<&str> for PreparationError {
    fn from(value: &str) -> Self {
        Self::Invalid(value.into())
    }
}

impl PreparationError {
    pub(crate) fn into_message(self) -> Result<String, HttpResponse> {
        let (code, message) = match self {
            Self::Invalid(message) => return Ok(message),
            Self::Quota(error) => return Err(token_admission_error(error)),
            Self::Reference(response) => return Err(response),
            Self::Capacity => (
                "response_storage_capacity",
                "background Responses storage capacity unavailable; this attempt was not sent to the provider",
            ),
            Self::Storage => (
                "response_storage_unavailable",
                "background Responses ownership storage unavailable; this attempt was not sent to the provider",
            ),
        };
        let mut response = HttpResponse::json(
            503,
            object([(
                "error",
                object([
                    ("type", Json::string("gateway_error")),
                    ("code", Json::string(code)),
                    ("message", Json::string(message)),
                    ("retryable", Json::Bool(true)),
                    ("details", object([("attempt_sent", Json::Bool(false))])),
                ]),
            )]),
        );
        response.headers.push(("Retry-After".into(), "60".into()));
        Err(response)
    }
}

pub(super) fn initialize(db: &Database) -> Result<(), String> {
    let connection = db.connect()?;
    // Reconcile once on process startup; subsequent reservations use O(1)
    // transactional counters, including across overlapping gateway processes.
    connection.exec(
        "PRAGMA synchronous=FULL; BEGIN IMMEDIATE;
         CREATE TABLE IF NOT EXISTS response_job_inventory(
           id INTEGER PRIMARY KEY CHECK(id=1), records INTEGER NOT NULL
           CHECK(typeof(records)='integer' AND records>=0));
         INSERT INTO response_job_inventory(id,records)
           SELECT 1,COUNT(*) FROM response_job_accounts WHERE true
           ON CONFLICT(id) DO UPDATE SET records=excluded.records;
         CREATE TRIGGER IF NOT EXISTS response_inventory_insert AFTER INSERT ON response_job_accounts
           BEGIN UPDATE response_job_inventory SET records=records+1 WHERE id=1; END;
         CREATE TRIGGER IF NOT EXISTS response_inventory_delete AFTER DELETE ON response_job_accounts
           BEGIN UPDATE response_job_inventory SET records=records-1 WHERE id=1; END;
         COMMIT;",
    )
}

pub(super) fn count(connection: &DbConnection) -> Result<u64, String> {
    if let Some(count) = read_count(connection)? {
        return Ok(count);
    }
    // This row is derived metadata, not ownership. Rebuild a missing row from
    // authoritative records under the caller's IMMEDIATE transaction.
    connection.exec(
        "INSERT INTO response_job_inventory(id,records)
         SELECT 1,COUNT(*) FROM response_job_accounts WHERE true
         ON CONFLICT(id) DO NOTHING",
    )?;
    read_count(connection)?.ok_or_else(|| "Responses inventory unavailable".into())
}

fn read_count(connection: &DbConnection) -> Result<Option<u64>, String> {
    let mut row = connection
        .prepare("SELECT records,typeof(records) FROM response_job_inventory WHERE id=1")?;
    if row.step()? != SQLITE_ROW {
        return Ok(None);
    }
    if row.text(1) != "integer" || row.integer(0) < 0 {
        return Err("Responses inventory unavailable".into());
    }
    Ok(Some(row.integer(0) as u64))
}

pub(super) fn maximum() -> u64 {
    env_u64("RESPONSES_JOB_MAX_RECORDS", 100_000).clamp(1, 1_000_000)
}
