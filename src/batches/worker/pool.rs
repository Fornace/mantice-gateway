//! Persistent call workers. Each settled call frees a slot independently.
use super::*;

struct Job {
    batch: queue::Batch,
    call: queue::Call,
}
struct Completion {
    worker: usize,
    batch: queue::Batch,
    outcome: BatchResult<Option<native::Deferred>>,
}

pub(super) struct Pool<'scope, 'env: 'scope> {
    scope: &'scope thread::Scope<'scope, 'env>,
    state: &'env Arc<AppState>,
    token: &'env str,
    workers: Vec<(mpsc::Sender<Job>, bool)>,
    done: mpsc::Sender<Completion>,
    results: mpsc::Receiver<Completion>,
    handles: Vec<Option<thread::ScopedJoinHandle<'scope, ()>>>,
    deferred: BTreeMap<String, (queue::Batch, Vec<native::Deferred>)>,
}

impl<'scope, 'env: 'scope> Pool<'scope, 'env> {
    pub(super) fn new(
        scope: &'scope thread::Scope<'scope, 'env>,
        state: &'env Arc<AppState>,
        token: &'env str,
    ) -> Self {
        let (done, results) = mpsc::channel();
        Self {
            scope,
            state,
            token,
            workers: Vec::new(),
            done,
            results,
            handles: Vec::new(),
            deferred: BTreeMap::new(),
        }
    }

    pub(super) fn active(&self) -> usize {
        self.workers.iter().filter(|(_, active)| *active).count()
    }

    pub(super) fn submit(&mut self, batch: &queue::Batch, call: queue::Call) -> BatchResult<()> {
        let worker = match self.workers.iter().position(|(_, active)| !active) {
            Some(worker) => worker,
            None => {
                let worker = self.workers.len();
                let sender = self.spawn(worker);
                self.workers.push((sender, false));
                worker
            }
        };
        self.workers[worker]
            .0
            .send(Job {
                batch: batch.clone(),
                call,
            })
            .map_err(|_| BatchError::from("batch call worker stopped".to_string()))?;
        self.workers[worker].1 = true;
        Ok(())
    }

    pub(super) fn complete(&mut self, wait: bool) -> BatchResult<bool> {
        let completion = if wait {
            match self.results.recv_timeout(Duration::from_secs(1)) {
                Ok(value) => value,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some(worker) = self.handles.iter().enumerate().position(|(i, handle)| {
                        self.workers[i].1
                            && handle.as_ref().is_some_and(|handle| handle.is_finished())
                    }) {
                        self.workers[worker].1 = false;
                        let _ = self.handles[worker].take().expect("finished worker").join();
                        return Err("batch call worker exited without result; dispatched outcome retained unknown"
                            .to_string().into());
                    }
                    return Ok(false);
                }
                Err(error) => return Err(format!("batch call worker stopped: {error}").into()),
            }
        } else {
            match self.results.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Empty) => return Ok(false),
                Err(error) => return Err(format!("batch call worker stopped: {error}").into()),
            }
        };
        self.workers[completion.worker].1 = false;
        let batch = completion.batch;
        if let Some(work) = completion.outcome? {
            self.deferred
                .entry(batch.id.clone())
                .or_insert_with(|| (batch.clone(), Vec::new()))
                .1
                .push(work);
        }
        finalize::settle(&self.state.db, self.token, &batch.id, &batch.owner)?;
        Ok(true)
    }

    pub(super) fn flush_deferred(&mut self) -> BatchResult<()> {
        for (_, (batch, work)) in std::mem::take(&mut self.deferred) {
            native::submit_deferred(
                self.state,
                self.token,
                &batch.id,
                &batch.endpoint,
                batch.expires_at,
                work,
            )?;
        }
        Ok(())
    }

    // Preserve custody even after a scheduler error or generation freeze.
    pub(super) fn drain(&mut self) -> BatchResult<()> {
        let mut first_error = None;
        while self.active() != 0 {
            if let Err(error) = self.complete(true) {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
        }
        let flushed = self.flush_deferred();
        first_error.map_or(flushed, Err)
    }

    fn spawn(&mut self, worker: usize) -> mpsc::Sender<Job> {
        let (sender, jobs) = mpsc::channel::<Job>();
        let state = self.state;
        let token = self.token;
        let done = self.done.clone();
        let handle = self.scope.spawn(move || {
            for Job { batch, call } in jobs {
                let outcome = execute(
                    state,
                    token,
                    &batch.id,
                    &batch.endpoint,
                    batch.prefer_batch,
                    batch.expires_at,
                    call,
                );
                let _ = done.send(Completion {
                    worker,
                    batch,
                    outcome,
                });
            }
        });
        self.handles.push(Some(handle));
        sender
    }
}
