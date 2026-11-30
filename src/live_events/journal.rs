//! Bounded failure receipts, emitted only by the existing persistence worker.

use std::io::Write;

use super::*;

pub(super) fn write_failures(writer: &mut impl Write, events: &[StoredEvent]) {
    for event in events {
        let prefix = match event.kind.as_str() {
            "request_finished" => "mantice_request_failure",
            "attempt_finished" => "mantice_attempt_failure",
            _ => continue,
        };
        let payload = match Json::parse(&event.payload) {
            Ok(payload) => payload,
            Err(error) => {
                eprintln!("failure journal invalid event: {error}");
                continue;
            }
        };
        let status = payload.get("status").and_then(Json::as_u64);
        let transport_failure = event.kind == "attempt_finished"
            && payload
                .get("transport_failure")
                .is_some_and(|value| value != &Json::Null);
        if status.is_some_and(|status| status >= 400) || transport_failure {
            // LiveEvent encodes bounded metadata, never prompts or upstream
            // bodies. Keep attempt attribution beyond the live ring's expiry.
            // Queue limits and drop accounting remain shared with persistence.
            // A broken journal must not panic the worker or prevent DB writes.
            let _ = writeln!(
                writer,
                "{prefix} {}",
                String::from_utf8_lossy(&event.payload)
            );
        }
    }
}
