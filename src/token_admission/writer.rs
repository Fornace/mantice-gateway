//! Ordinary quota admissions only. Async job and batch ownership use their own transactions.
use super::{AdmissionError, evaluate};
use crate::{Database, DbConnection, TokenQuota};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, mpsc};

const CAP: usize = 48;
type Decision = Result<TokenQuota, AdmissionError>;
struct Request {
    hash: String,
    now: u64,
    reply: mpsc::Sender<Decision>,
}

#[derive(Default)]
struct Counts {
    requests: AtomicU64,
    batches: AtomicU64,
    errors: AtomicU64,
}

pub(crate) struct Writer {
    tx: mpsc::Sender<Request>,
    counts: Arc<Counts>,
}

impl Writer {
    pub(crate) fn new(db: Database) -> Result<Self, String> {
        // Each synchronous HTTP caller can have at most one outstanding admission.
        // Channel capacity is thus bounded by existing request admission, not by traffic history.
        let (tx, rx) = mpsc::channel();
        let counts = Arc::new(Counts::default());
        let counters = counts.clone();
        std::thread::Builder::new()
            .name("quota-writer".into())
            .spawn(move || serve(db, rx, counters))
            .map_err(|e| format!("start quota writer: {e}"))?;
        Ok(Self { tx, counts })
    }

    pub(crate) fn admit(&self, hash: &str, now: u64) -> Decision {
        let (reply, result) = mpsc::channel();
        self.tx
            .send(Request {
                hash: hash.into(),
                now,
                reply,
            })
            .map_err(|_| AdmissionError::Database("quota writer unavailable".into()))?;
        result.recv().map_err(|_| {
            AdmissionError::Database("quota writer stopped before acknowledgement".into())
        })?
    }

    pub(crate) fn metrics(&self) -> String {
        format!(
            concat!(
                "# TYPE llm_gateway_quota_writer_requests_total counter\nllm_gateway_quota_writer_requests_total {}\n",
                "# TYPE llm_gateway_quota_writer_batches_total counter\nllm_gateway_quota_writer_batches_total {}\n",
                "# TYPE llm_gateway_quota_writer_storage_errors_total counter\nllm_gateway_quota_writer_storage_errors_total {}\n"
            ),
            self.counts.requests.load(Relaxed),
            self.counts.batches.load(Relaxed),
            self.counts.errors.load(Relaxed)
        )
    }
}

fn serve(db: Database, rx: mpsc::Receiver<Request>, counts: Arc<Counts>) {
    let mut connection = None;
    let mut batch = Vec::with_capacity(CAP);
    while let Ok(first) = rx.recv() {
        batch.push(first);
        batch.extend(rx.try_iter().take(CAP - 1)); // Never wait to fill a batch.
        let result = (|| {
            let c = match &mut connection {
                Some(c) => c,
                None => connection.insert(db.connect()?),
            };
            transact(c, &batch)
        })();
        counts.requests.fetch_add(batch.len() as u64, Relaxed);
        counts.batches.fetch_add(1, Relaxed);
        match result {
            Ok(decisions) => {
                for (request, decision) in batch.drain(..).zip(decisions) {
                    if matches!(decision, Err(AdmissionError::Database(_))) {
                        counts.errors.fetch_add(1, Relaxed);
                    }
                    let _ = request.reply.send(decision);
                }
            }
            Err(error) => {
                // Closing rolls back any still-open transaction. Never reuse a poisoned handle,
                // replay a possibly committed command, or acknowledge speculative decisions.
                drop(connection.take());
                counts.errors.fetch_add(batch.len() as u64, Relaxed);
                for request in batch.drain(..) {
                    let _ = request
                        .reply
                        .send(Err(AdmissionError::Database(error.clone())));
                }
            }
        }
    }
}

fn transact(c: &DbConnection, batch: &[Request]) -> Result<Vec<Decision>, String> {
    c.exec("BEGIN IMMEDIATE")?;
    let mut decisions = Vec::with_capacity(batch.len());
    for r in batch {
        // An individual token write can fail after its group counter has changed.
        // Isolate each member so that rollback never undoes a different valid admission.
        if batch.len() > 1 {
            c.exec("SAVEPOINT admission")?;
        }
        let decision = evaluate(c, &r.hash, r.now, true, None);
        if decision.is_err() {
            let rollback = if batch.len() == 1 {
                "ROLLBACK"
            } else {
                "ROLLBACK TO admission"
            };
            c.exec(rollback).map_err(|e| match &decision {
                Err(AdmissionError::Database(original)) => format!("{original}; {rollback}: {e}"),
                _ => format!("{rollback}: {e}"),
            })?;
            if batch.len() == 1 {
                return Ok(vec![decision]);
            }
        }
        if batch.len() > 1 {
            c.exec("RELEASE admission")?;
        }
        decisions.push(decision);
    }
    c.exec("COMMIT")?;
    Ok(decisions)
}
