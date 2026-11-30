use super::*;

pub(super) struct Observation {
    scope: String,
    request_id: String,
    model: String,
    event_id: u64,
    at_ms: u64,
    kind: &'static str,
    reason: &'static str,
    status: u16,
}

impl Observation {
    pub(super) fn from_event(event: &LiveEvent, event_id: u64, at_ms: u64) -> Option<Self> {
        if event.session_scope.is_empty()
            || !(matches!(event.kind, "request_started" | "request_finished")
                || event.reason == "content_policy_violation")
        {
            return None;
        }
        Some(Self {
            scope: event.session_scope.clone(),
            request_id: event.request_id.clone(),
            model: event.model.clone(),
            event_id,
            at_ms,
            kind: event.kind,
            reason: event.reason,
            status: event.status,
        })
    }
}

pub(super) fn persist(database: &Database, event: &Observation) -> Result<(), String> {
    store::transaction(database, |connection| {
        if event.kind == "request_started" {
            store::capacity(connection, &event.scope)?;
            let mut write = connection.prepare(
                "INSERT INTO session_diagnostic_incidents(
                scope,request_id,started_event_id,model,phase,reason,status,updated_at_ms)
                VALUES(?1,?2,?3,?4,'active','accepted',0,?5)
                ON CONFLICT(scope) DO UPDATE SET request_id=excluded.request_id,
                started_event_id=excluded.started_event_id,model=excluded.model,
                phase='active',reason='accepted',status=0,updated_at_ms=excluded.updated_at_ms,
                policy_blocked=0,lease_hash='',lease_until_ms=0,attempts=0,
                not_before_ms=0,last_action='new_request_observed',owner_hash=''
                WHERE excluded.started_event_id>session_diagnostic_incidents.started_event_id",
            )?;
            write.bind_text(1, &event.scope)?;
            write.bind_text(2, &event.request_id)?;
            write.bind_i64(3, event.event_id.min(i64::MAX as u64) as i64)?;
            write.bind_text(4, &event.model)?;
            write.bind_i64(5, event.at_ms.min(i64::MAX as u64) as i64)?;
            return write.done();
        }
        let policy = event.reason == "content_policy_violation";
        let phase = if policy {
            "policy_blocked"
        } else if event.reason == "client_disconnected" {
            "client_disconnected"
        } else if event.reason == "upstream_success" && (200..300).contains(&event.status) {
            "gateway_success"
        } else if event.status >= 400 {
            "failed"
        } else {
            "needs_attention"
        };
        let mut write = connection.prepare(
            "UPDATE session_diagnostic_incidents SET
            phase=CASE WHEN policy_blocked=1 THEN 'policy_blocked' ELSE ?1 END,
            reason=CASE WHEN policy_blocked=1 THEN reason ELSE ?2 END,
            status=?3,updated_at_ms=?4,policy_blocked=MAX(policy_blocked,?5),
            lease_hash='',lease_until_ms=0,last_action='terminal_observed',owner_hash=''
            WHERE scope=?6 AND request_id=?7",
        )?;
        write.bind_text(1, phase)?;
        write.bind_text(2, event.reason)?;
        write.bind_i64(3, i64::from(event.status))?;
        write.bind_i64(4, event.at_ms.min(i64::MAX as u64) as i64)?;
        write.bind_i64(5, i64::from(policy))?;
        write.bind_text(6, &event.scope)?;
        write.bind_text(7, &event.request_id)?;
        write.done()
    })
}
