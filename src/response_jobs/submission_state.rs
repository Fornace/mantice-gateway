use super::*;

enum Phase {
    Prepared,
    Started,
    Finished,
}

/// Creation only: retrieval and cancellation never acquire a submission guard.
pub(super) struct Guard {
    db: Database,
    job_id: String,
    phase: Mutex<Phase>,
}

impl Guard {
    pub(super) fn new(db: &Database, job_id: &str) -> Self {
        Self {
            db: db.clone(),
            job_id: job_id.into(),
            phase: Mutex::new(Phase::Prepared),
        }
    }

    /// Commit the send fence before provider I/O. Never reclaim a started POST
    /// from elapsed time or a dead process: acceptance could have happened.
    pub(super) fn begin(&self) -> Result<(), HttpResponse> {
        let mut phase = self.phase.lock().expect("Responses submission phase");
        if !matches!(*phase, Phase::Prepared) {
            return Err(HttpResponse::error(
                409,
                "Responses submission already started",
            ));
        }
        match self.transition("prepared", "submitting") {
            Ok(true) => {
                *phase = Phase::Started;
                Ok(())
            }
            _ => Err(HttpResponse::error(
                503,
                "Responses submission journal unavailable; no provider request was sent",
            )),
        }
    }

    pub(super) fn finish(&self, outcome: &inference_stream::Outcome) {
        let next = if definitely_not_sent(outcome) {
            "not_sent"
        } else if matches!(&outcome.response, Ok(r) if (400..500).contains(&r.status) && r.status != 408)
        {
            "rejected"
        } else {
            "submission_unknown"
        };
        let mut phase = self.phase.lock().expect("Responses submission phase");
        if !matches!(*phase, Phase::Started) {
            return;
        }
        // Resource observation wins: a failed later GET cannot turn an already
        // accepted creation into a rejection or make it eligible for replay.
        if self.transition("submitting", next).is_ok() {
            *phase = Phase::Finished;
        } else {
            eprintln!("Responses submission outcome journal unavailable");
        }
    }

    fn transition(&self, expected: &str, next: &str) -> Result<bool, String> {
        let connection = self.db.connect()?;
        connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE")?;
        let mut update = connection.prepare(
            "UPDATE response_job_accounts SET state=?,updated_at=?
             WHERE job_id=? AND state=? AND upstream_id='' AND settled=0",
        )?;
        update.bind_text(1, next)?;
        update.bind_i64(2, unix_seconds() as i64)?;
        update.bind_text(3, &self.job_id)?;
        update.bind_text(4, expected)?;
        update.done()?;
        drop(update);
        let mut changed = connection.prepare("SELECT changes()")?;
        let result = changed.step()? == SQLITE_ROW && changed.integer(0) == 1;
        drop(changed);
        connection.exec("COMMIT")?;
        Ok(result)
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let (expected, next) = match *self.phase.lock().expect("Responses submission phase") {
            Phase::Prepared => ("prepared", "not_sent"),
            Phase::Started => ("submitting", "submission_unknown"),
            Phase::Finished => return,
        };
        if self.transition(expected, next).is_err() {
            eprintln!("Responses submission cleanup journal unavailable");
        }
    }
}

pub(super) fn definitely_not_sent(outcome: &inference_stream::Outcome) -> bool {
    use upstream_http::{Error, TransportPhase};
    !outcome.started
        && matches!(
            &outcome.response,
            Err(Error::InvalidRequest(_))
                | Err(Error::Transport {
                    // libcurl: DNS resolution or connect() failed. Zero byte
                    // counters alone do not establish that a POST was not sent.
                    code: 5..=7,
                    phase: TransportPhase::Connect,
                    ..
                })
        )
}
