mod event_ids;
pub(crate) mod incidents;
mod journal;
mod persistence;
mod policy_evidence;
mod rejection_evidence;
mod stream;
pub(crate) mod trace;

use std::collections::VecDeque;
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Database, Json, object, upstream_http::TransportPhase};

const RING_BYTES: usize = 4 * 1024 * 1024;
const PERSIST_QUEUE: usize = 4_096;
pub(super) const RETENTION_SECONDS: u64 = 1_200;
pub(super) const RETENTION_ROWS: u64 = 100_000;

#[derive(Clone, Debug)]
pub struct LiveEvent {
    kind: &'static str,
    request_id: String,
    edge_request_id: String,
    session_scope: String,
    model: String,
    endpoint: String,
    group: String,
    provider_id: String,
    deployment_id: String,
    upstream_model: String,
    attempt: u64,
    failover_depth: u64,
    candidate_count: u64,
    status: u16,
    latency_ms: u64,
    reason: &'static str,
    policy_evidence: &'static str,
    policy_error_code: &'static str,
    rejection_evidence: Json,
    transport_failure: Json,
}

impl LiveEvent {
    pub fn request(
        kind: &'static str,
        request_id: &str,
        model: &str,
        reason: &'static str,
    ) -> Self {
        Self {
            kind,
            request_id: clipped(request_id),
            edge_request_id: String::new(),
            session_scope: String::new(),
            model: clipped(model),
            endpoint: String::new(),
            group: String::new(),
            provider_id: String::new(),
            deployment_id: String::new(),
            upstream_model: String::new(),
            attempt: 0,
            failover_depth: 0,
            candidate_count: 0,
            status: 0,
            latency_ms: 0,
            reason,
            policy_evidence: "",
            policy_error_code: "",
            rejection_evidence: Json::Null,
            transport_failure: Json::Null,
        }
    }

    pub fn endpoint(mut self, value: &str) -> Self {
        self.endpoint = clipped(value);
        self
    }

    pub(super) fn edge_request_id(mut self, value: Option<&str>) -> Self {
        // Nginx owns a 16-random-byte, lowercase hexadecimal correlation ID.
        // Do not log arbitrary header text or treat this as authentication.
        self.edge_request_id = value
            .filter(|id| {
                id.len() == 32
                    && id
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .unwrap_or_default()
            .to_string();
        self
    }

    pub fn route(
        mut self,
        group: &str,
        provider_id: &str,
        deployment_id: &str,
        upstream_model: &str,
        attempt: u64,
        failover_depth: u64,
    ) -> Self {
        self.group = clipped(group);
        self.provider_id = clipped(provider_id);
        self.deployment_id = clipped(deployment_id);
        self.upstream_model = clipped(upstream_model);
        self.attempt = attempt;
        self.failover_depth = failover_depth;
        self
    }

    pub fn candidates(mut self, count: usize) -> Self {
        self.candidate_count = count as u64;
        self
    }

    pub fn outcome(mut self, status: u16, latency_ms: u64) -> Self {
        self.status = status;
        self.latency_ms = latency_ms;
        self
    }

    fn encode(&self, id: u64, at_ms: u64) -> Vec<u8> {
        object([
            ("id", Json::number(id)),
            ("at_ms", Json::number(at_ms)),
            ("type", Json::string(self.kind)),
            ("request_id", Json::string(&self.request_id)),
            ("edge_request_id", Json::string(&self.edge_request_id)),
            ("session_scope", Json::string(&self.session_scope)),
            ("model", Json::string(&self.model)),
            ("endpoint", Json::string(&self.endpoint)),
            ("group", Json::string(&self.group)),
            ("provider_id", Json::string(&self.provider_id)),
            ("deployment_id", Json::string(&self.deployment_id)),
            ("upstream_model", Json::string(&self.upstream_model)),
            ("attempt", Json::number(self.attempt)),
            ("failover_depth", Json::number(self.failover_depth)),
            ("candidate_count", Json::number(self.candidate_count)),
            ("status", Json::number(self.status)),
            ("latency_ms", Json::number(self.latency_ms)),
            ("reason", Json::string(self.reason)),
            ("policy_evidence", Json::string(self.policy_evidence)),
            ("policy_error_code", Json::string(self.policy_error_code)),
            ("rejection_evidence", self.rejection_evidence.clone()),
            ("transport_failure", self.transport_failure.clone()),
        ])
        .encode()
        .into_bytes()
    }
}

#[derive(Clone, Debug)]
pub(super) struct StoredEvent {
    pub id: u64,
    pub at_ms: u64,
    pub kind: String,
    pub payload: Vec<u8>,
}

impl StoredEvent {
    fn bytes(&self) -> usize {
        self.payload.len() + self.kind.len() + 32
    }
}

#[derive(Default)]
struct RingState {
    events: VecDeque<StoredEvent>,
    bytes: usize,
}

impl RingState {
    fn push(&mut self, event: StoredEvent) {
        let bytes = event.bytes();
        if bytes > RING_BYTES {
            return;
        }
        while self.bytes.saturating_add(bytes) > RING_BYTES {
            let Some(removed) = self.events.pop_front() else {
                break;
            };
            self.bytes = self.bytes.saturating_sub(removed.bytes());
        }
        self.bytes += bytes;
        self.events.push_back(event);
    }

    fn cursor_for_tail(&self, tail: usize) -> u64 {
        self.events
            .len()
            .checked_sub(tail.saturating_add(1))
            .and_then(|index| self.events.get(index))
            .map(|event| event.id)
            .unwrap_or(0)
    }
}

pub(super) struct Shared {
    // The replay reader must open the database the gateway already verified and
    // opened, not re-derive it from `DATABASE_PATH`: a relative value there
    // resolves against the working directory at read time, and `sqlite3_open`
    // would create that file rather than report it missing.
    pub(super) database: Database,
    ring: Mutex<RingState>,
    changed: Condvar,
}

pub struct LiveEventHub {
    pub(crate) incidents: incidents::Ledger,
    shared: Arc<Shared>,
    event_ids: event_ids::Allocator,
    next_request_id: AtomicU64,
    instance_id: String,
    persistence: mpsc::SyncSender<StoredEvent>,
    streams: mpsc::SyncSender<stream::StreamJob>,
    persistence_drops: AtomicU64,
}

impl LiveEventHub {
    pub fn new(database: Database) -> Result<Self, String> {
        let incidents = incidents::Ledger::new(database.clone());
        let instance_id = crate::secure_random::secret()?[..12].to_string();
        let replay = persistence::initialize(&database)?;
        let mut ring = RingState::default();
        let mut latest = now_millis().saturating_mul(1_000);
        for event in replay {
            latest = latest.max(event.id);
            ring.push(event);
        }
        let shared = Arc::new(Shared {
            database: database.clone(),
            ring: Mutex::new(ring),
            changed: Condvar::new(),
        });
        let (persistence, receiver) = mpsc::sync_channel(PERSIST_QUEUE);
        persistence::spawn(database, receiver);
        let streams = stream::spawn(shared.clone());
        Ok(Self {
            incidents,
            shared,
            event_ids: event_ids::Allocator::new(latest),
            next_request_id: AtomicU64::new(0),
            instance_id,
            persistence,
            streams,
            persistence_drops: AtomicU64::new(0),
        })
    }

    pub fn request_id(&self) -> String {
        let sequence = self.next_request_id.fetch_add(1, Ordering::Relaxed) + 1;
        format!(
            "req-live-{}-{:x}-{sequence:x}",
            self.instance_id,
            now_millis()
        )
    }

    pub fn emit(&self, event: LiveEvent) {
        // Event labels are static application-owned strings. New labels must
        // remain observable without maintaining a second whitelist: a missing
        // entry used to panic the inference worker on ordinary context errors
        // in debug builds, while release builds accepted the identical event.
        let id = self.allocate_event_id();
        let at_ms = now_millis();
        self.incidents.observe(&event, id, at_ms);
        let stored = StoredEvent {
            id,
            at_ms,
            kind: event.kind.to_string(),
            payload: event.encode(id, at_ms),
        };
        {
            let mut ring = self.shared.ring.lock().expect("live event ring lock");
            ring.push(stored.clone());
            self.shared.changed.notify_all();
        }
        if self.persistence.try_send(stored).is_err() {
            self.persistence_drops.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn handoff_stream(&self, stream: TcpStream, cursor: u64) -> Result<(), TcpStream> {
        self.streams
            .try_send(stream::StreamJob { stream, cursor })
            .map_err(|error| match error {
                mpsc::TrySendError::Full(job) | mpsc::TrySendError::Disconnected(job) => job.stream,
            })
    }

    pub fn snapshot_sse(&self, cursor: u64) -> Vec<u8> {
        stream::snapshot(&self.shared, cursor)
    }

    pub fn tail_cursor(&self, tail: usize) -> u64 {
        self.shared
            .ring
            .lock()
            .expect("live event ring lock")
            .cursor_for_tail(tail.clamp(1, 2_000))
    }

    fn allocate_event_id(&self) -> u64 {
        self.event_ids.next(now_millis())
    }
}

pub fn status_reason(status: u16) -> &'static str {
    match status {
        401 | 403 => "upstream_auth",
        402 => "upstream_payment",
        404 => "capability_miss",
        408 | 504 => "upstream_timeout",
        429 => "upstream_rate_limit",
        500 | 502 | 503 => "upstream_unavailable",
        409 | 425 => "upstream_retryable",
        _ => "upstream_error",
    }
}

pub fn transport_reason(code: i32, phase: TransportPhase) -> &'static str {
    if phase == TransportPhase::Response {
        return if code == 28 {
            "request_deadline"
        } else {
            "transport_response"
        };
    }
    match code {
        28 => "transport_timeout",
        5..=7 => "transport_connect",
        35 | 51 | 58 | 60 => "transport_tls",
        23 | 26 | 55 | 56 => "transport_io",
        _ => "transport_error",
    }
}

fn clipped(value: &str) -> String {
    value.chars().take(256).collect()
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u64::MAX as u128) as u64
}
