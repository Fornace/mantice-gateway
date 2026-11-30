use std::net::TcpStream;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};

use crate::{
    AppState, ConnectionRejection, InferenceAdmission, reject_connection, serve_connection,
};

pub(crate) struct ThreadPool {
    sender: Option<mpsc::SyncSender<TcpStream>>,
    available: Arc<AtomicUsize>,
    admission: Option<Arc<InferenceAdmission>>,
    workers: Vec<JoinHandle<()>>,
}

impl ThreadPool {
    pub(crate) fn new(
        size: usize,
        queue_capacity: usize,
        state: Arc<AppState>,
        control_only: bool,
    ) -> Self {
        let admission_capacity = size.saturating_add(queue_capacity);
        let (sender, receiver) = mpsc::sync_channel::<TcpStream>(admission_capacity);
        let receiver = Arc::new(Mutex::new(receiver));
        let available = Arc::new(AtomicUsize::new(admission_capacity));
        let admission = (!control_only).then(|| state.inference_admission.clone());
        let mut workers = Vec::new();
        for _ in 0..size {
            let receiver = receiver.clone();
            let state = state.clone();
            let available = available.clone();
            let admission = admission.clone();
            workers.push(thread::spawn(move || {
                loop {
                    let stream = match receiver.lock().expect("receiver lock").recv() {
                        Ok(stream) => stream,
                        Err(_) => break,
                    };
                    let _retirement =
                        (!control_only).then(crate::deployment_retirement::RequestScope::enter);
                    if !control_only && state.shutting_down.load(Ordering::Acquire) {
                        reject_connection(stream, ConnectionRejection::Draining);
                    } else if let Err(error) = serve_connection(stream, &state, control_only) {
                        eprintln!("connection error: {error}");
                    }
                    available.fetch_add(1, Ordering::Release);
                    if let Some(admission) = &admission {
                        admission.finish();
                    }
                }
            }));
        }
        Self {
            sender: Some(sender),
            available,
            admission,
            workers,
        }
    }

    pub(crate) fn execute(&self, stream: TcpStream) {
        if self
            .admission
            .as_ref()
            .is_some_and(|admission| !admission.try_admit())
        {
            reject_connection(stream, ConnectionRejection::Quiescing);
            return;
        }
        let Some(sender) = &self.sender else {
            self.finish_admission();
            reject_connection(stream, ConnectionRejection::WorkerPoolUnavailable);
            return;
        };
        let mut permits = self.available.load(Ordering::Acquire);
        loop {
            if permits == 0 {
                self.finish_admission();
                reject_connection(stream, ConnectionRejection::WorkerCapacityFull);
                return;
            }
            match self.available.compare_exchange_weak(
                permits,
                permits - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(observed) => permits = observed,
            }
        }
        if let Err(error) = sender.try_send(stream) {
            self.available.fetch_add(1, Ordering::Release);
            self.finish_admission();
            let stream = match error {
                mpsc::TrySendError::Full(stream) | mpsc::TrySendError::Disconnected(stream) => {
                    stream
                }
            };
            reject_connection(stream, ConnectionRejection::WorkerQueueFull);
        }
    }

    fn finish_admission(&self) {
        if let Some(admission) = &self.admission {
            admission.finish();
        }
    }
}

impl Drop for ThreadPool {
    fn drop(&mut self) {
        self.sender.take();
        while let Some(worker) = self.workers.pop() {
            let _ = worker.join();
        }
    }
}
