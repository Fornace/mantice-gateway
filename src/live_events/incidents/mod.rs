//! Durable diagnostic inventory, not permission to replay a client request.
//!
//! Ingress is bounded and best effort: inference never waits for this database.
//! A worker MUST independently fence the client's current turn before an action.
//! In particular, gateway success does not prove client delivery or progress.
mod admin;
mod lease;
mod observation;
mod store;

use super::*;
use crate::*;
use std::sync::atomic::AtomicBool;

pub(crate) use admin::handle;

pub(crate) struct Ledger {
    database: Database,
    sender: mpsc::SyncSender<observation::Observation>,
    healthy: Arc<AtomicBool>,
    pending: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
}

impl Ledger {
    pub(super) fn new(database: Database) -> Self {
        let healthy = Arc::new(AtomicBool::new(true));
        let pending = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));
        let (sender, receiver) = mpsc::sync_channel(1_024);
        let worker_db = database.clone();
        let worker_health = healthy.clone();
        let worker_pending = pending.clone();
        let worker_dropped = dropped.clone();
        let spawn = std::thread::Builder::new()
            .name("incident-ledger".into())
            .spawn(move || {
                if store::initialize(&worker_db).is_err() {
                    worker_health.store(false, Ordering::Release);
                    eprintln!("incident ledger initialization unavailable; inference unaffected");
                    return;
                }
                while let Ok(observation) = receiver.recv() {
                    if observation::persist(&worker_db, &observation).is_err() {
                        worker_dropped.fetch_add(1, Ordering::Relaxed);
                        if worker_health.swap(false, Ordering::AcqRel) {
                            eprintln!(
                                "incident ledger observation lost; diagnostic claims disabled"
                            );
                        }
                    }
                    worker_pending.fetch_sub(1, Ordering::Release);
                }
            });
        if spawn.is_err() {
            healthy.store(false, Ordering::Release);
            eprintln!("incident ledger worker unavailable; inference unaffected");
        }
        Self {
            database,
            sender,
            healthy,
            pending,
            dropped,
        }
    }

    pub(super) fn observe(&self, event: &LiveEvent, id: u64, at_ms: u64) {
        let Some(observation) = observation::Observation::from_event(event, id, at_ms) else {
            return;
        };
        self.pending.fetch_add(1, Ordering::AcqRel);
        if self.sender.try_send(observation).is_err() {
            self.pending.fetch_sub(1, Ordering::Release);
            self.dropped.fetch_add(1, Ordering::Relaxed);
            if self.healthy.swap(false, Ordering::AcqRel) {
                eprintln!("incident ledger ingress lost; diagnostic claims disabled");
            }
        }
    }

    fn claimable(&self) -> bool {
        self.healthy.load(Ordering::Acquire) && self.pending.load(Ordering::Acquire) == 0
    }
}
