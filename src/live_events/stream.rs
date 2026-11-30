use std::io::Write;
use std::net::TcpStream;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use super::{Database, Shared, StoredEvent};

const STREAM_WORKERS: usize = 4;
const HEARTBEAT: Duration = Duration::from_secs(10);
const ROTATE_AFTER: Duration = Duration::from_secs(55);
const MERGE_ROWS: i64 = 10_000;

pub(super) struct StreamJob {
    pub stream: TcpStream,
    pub cursor: u64,
}

pub(super) fn spawn(shared: Arc<Shared>) -> mpsc::SyncSender<StreamJob> {
    let (sender, receiver) = mpsc::sync_channel::<StreamJob>(0);
    let receiver = Arc::new(Mutex::new(receiver));
    for _ in 0..STREAM_WORKERS {
        let receiver = receiver.clone();
        let shared = shared.clone();
        thread::spawn(move || {
            loop {
                let job = match receiver.lock().expect("live stream receiver lock").recv() {
                    Ok(job) => job,
                    Err(_) => break,
                };
                let _ = serve(job.stream, &shared, job.cursor);
            }
        });
    }
    sender
}

pub(super) fn snapshot(shared: &Shared, cursor: u64) -> Vec<u8> {
    let (gap, mut events) = events_after(shared, cursor);
    if let Ok(persisted) = load_persisted_after(&shared.database, cursor) {
        events.extend(persisted);
        events.sort_by_key(|event| event.id);
        events.dedup_by_key(|event| event.id);
        cap_bytes(&mut events);
    }
    let effective_gap = if events
        .first()
        .is_some_and(|first| first.id <= cursor.saturating_add(1))
    {
        None
    } else {
        gap
    };
    let mut output = b"retry: 500\n\n".to_vec();
    if let Some((requested, oldest)) = effective_gap {
        output.extend_from_slice(gap_frame(requested, oldest).as_bytes());
    }
    for event in events {
        append_event(&mut output, &event);
    }
    output
}

fn load_persisted_after(database: &Database, cursor: u64) -> Result<Vec<StoredEvent>, String> {
    // Two bounded windows: the oldest rows after the cursor (replay continuity)
    // and the newest rows overall (recent cross-slot terminal events, which an
    // ASC LIMIT from an old cursor never reaches when SQLite holds more than
    // MERGE_ROWS retained rows).
    let connection = database.connect()?;
    let mut events = Vec::new();
    for ordering in ["ASC", "DESC"] {
        let sql = format!(
            "SELECT id,at_ms,event_type,payload FROM live_routing_events \
             WHERE id>? ORDER BY id {} LIMIT ?",
            ordering
        );
        let mut statement = connection.prepare(&sql)?;
        statement.bind_i64(1, cursor as i64)?;
        statement.bind_i64(2, MERGE_ROWS)?;
        while statement.step()? == crate::SQLITE_ROW {
            let event = StoredEvent {
                id: statement.integer(0).max(0) as u64,
                at_ms: statement.integer(1).max(0) as u64,
                kind: statement.text(2),
                payload: statement.text(3).into_bytes(),
            };
            if event_bytes(&event) <= super::RING_BYTES {
                events.push(event);
            }
        }
    }
    Ok(events)
}

fn cap_bytes(events: &mut Vec<StoredEvent>) {
    let mut total: usize = events.iter().map(event_bytes).sum();
    let mut drop_until = 0;
    while drop_until < events.len() && total > super::RING_BYTES {
        total = total.saturating_sub(event_bytes(&events[drop_until]));
        drop_until += 1;
    }
    events.drain(..drop_until);
}

fn event_bytes(event: &StoredEvent) -> usize {
    event.payload.len() + event.kind.len() + 32
}

fn serve(mut stream: TcpStream, shared: &Shared, mut cursor: u64) -> Result<(), String> {
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(|error| error.to_string())?;
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\n\
Content-Type: text/event-stream\r\n\
Cache-Control: no-cache, no-transform\r\n\
Connection: keep-alive\r\n\
X-Accel-Buffering: no\r\n\
X-Content-Type-Options: nosniff\r\n\r\n\
retry: 500\n\n",
        )
        .map_err(|error| error.to_string())?;
    let started = Instant::now();
    let mut sent_gap = false;
    while started.elapsed() < ROTATE_AFTER {
        let (gap, events) = events_after(shared, cursor);
        if !sent_gap {
            if let Some((requested, oldest)) = gap {
                stream
                    .write_all(gap_frame(requested, oldest).as_bytes())
                    .map_err(|error| error.to_string())?;
            }
            sent_gap = true;
        }
        if events.is_empty() {
            let guard = shared.ring.lock().expect("live event ring lock");
            if guard.events.back().is_some_and(|event| event.id > cursor) {
                drop(guard);
                continue;
            }
            let (guard, timeout) = shared
                .changed
                .wait_timeout(guard, HEARTBEAT)
                .expect("live event wait lock");
            drop(guard);
            if timeout.timed_out() {
                stream
                    .write_all(b": keepalive\n\n")
                    .map_err(|error| error.to_string())?;
            }
            continue;
        }
        let mut output = Vec::new();
        for event in events {
            cursor = event.id;
            append_event(&mut output, &event);
        }
        stream
            .write_all(&output)
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

fn events_after(shared: &Shared, cursor: u64) -> (Option<(u64, u64)>, Vec<StoredEvent>) {
    let ring = shared.ring.lock().expect("live event ring lock");
    let oldest = ring.events.front().map(|event| event.id);
    let gap = oldest
        .filter(|oldest| cursor > 0 && cursor.saturating_add(1) < *oldest)
        .map(|oldest| (cursor, oldest));
    let events = ring
        .events
        .iter()
        .filter(|event| event.id > cursor)
        .cloned()
        .collect();
    (gap, events)
}

fn append_event(output: &mut Vec<u8>, event: &StoredEvent) {
    output.extend_from_slice(b"id: ");
    output.extend_from_slice(event.id.to_string().as_bytes());
    output.extend_from_slice(b"\nevent: ");
    output.extend_from_slice(event.kind.as_bytes());
    output.extend_from_slice(b"\ndata: ");
    output.extend_from_slice(&event.payload);
    output.extend_from_slice(b"\n\n");
}

fn gap_frame(requested: u64, oldest: u64) -> String {
    format!(
        "event: gap\ndata: {{\"type\":\"gap\",\"requested_after\":{requested},\"oldest_id\":{oldest}}}\n\n"
    )
}
