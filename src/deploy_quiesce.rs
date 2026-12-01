use std::sync::atomic::Ordering;

use crate::{AppState, HttpResponse, Json, object, plugin, reload_routing};

pub(crate) fn handle(state: &AppState, method: &str, path: &str) -> Option<HttpResponse> {
    let response = match (method, path) {
        ("GET", "/admin/deploy/status") => state_response(state, "status"),
        ("POST", "/admin/deploy/quiesce") => quiesce(state),
        ("POST", "/admin/deploy/resume") => resume(state),
        ("POST", "/admin/deploy/freeze") => freeze(state),
        ("POST", "/admin/deploy/activate") => activate(state),
        ("POST", "/admin/deploy/drain") => drain(state),
        _ if path.starts_with("/admin/deploy/") => {
            HttpResponse::error(405, "deploy control method not allowed")
        }
        _ => return None,
    };
    Some(response)
}

pub(crate) fn quiesce(state: &AppState) -> HttpResponse {
    match state.inference_admission.quiesce_if_idle() {
        Ok(()) => {
            state.generation.drain();
            state.shutting_down.store(true, Ordering::Release);
            HttpResponse::json(
                200,
                object([
                    ("ok", Json::Bool(true)),
                    ("active", Json::number(0)),
                    ("status", Json::string("quiesced")),
                ]),
            )
        }
        Err(active) => HttpResponse::json(
            409,
            object([
                ("ok", Json::Bool(false)),
                ("active", Json::number(active)),
                ("status", Json::string("busy")),
            ]),
        ),
    }
}

pub(crate) fn resume(state: &AppState) -> HttpResponse {
    if crate::deployment_retirement::begun() {
        return HttpResponse::error(409, "retiring generation cannot resume");
    }
    if let Err(error) = plugin::active_plugin().on_deploy_activate(state) {
        return HttpResponse::error(
            503,
            format!("cannot resume stale plugin inventory: {error}"),
        );
    }
    let _routing_idle = state.routing_update.lock().expect("routing update lock");
    if let Err(error) = reload_routing(state) {
        return HttpResponse::error(503, format!("cannot resume stale routing: {error}"));
    }
    state.shutting_down.store(false, Ordering::Release);
    let active = state.inference_admission.resume();
    state.generation.resume();
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("active", Json::number(active)),
            ("status", Json::string("serving")),
        ]),
    )
}

fn freeze(state: &AppState) -> HttpResponse {
    state.generation.freeze();
    plugin::active_plugin().on_deploy_freeze();
    // Fence the final claim that observed background=true before freeze.
    // Polling status must not reacquire this writer lock every second.
    if let Err(error) = state
        .db
        .connect()
        .and_then(|connection| connection.exec("BEGIN IMMEDIATE; COMMIT"))
    {
        return HttpResponse::error(503, format!("batch freeze barrier failed: {error}"));
    }
    let _routing_idle = state.routing_update.lock().expect("routing update lock");
    state_response(state, "frozen")
}

fn activate(state: &AppState) -> HttpResponse {
    if crate::deployment_retirement::begun() {
        return HttpResponse::error(409, "retiring generation cannot activate");
    }
    // A warm candidate loaded its snapshot before the previous generation's
    // final writes. Read that committed state before enabling any background
    // work, particularly refresh-token rotation.
    if let Err(error) = plugin::active_plugin().on_deploy_activate(state) {
        return HttpResponse::error(
            503,
            format!("cannot activate stale plugin inventory: {error}"),
        );
    }
    let _routing_idle = state.routing_update.lock().expect("routing update lock");
    if let Err(error) = reload_routing(state) {
        return HttpResponse::error(503, format!("cannot activate stale routing: {error}"));
    }
    state.shutting_down.store(false, Ordering::Release);
    state.inference_admission.resume();
    state.generation.activate();
    state_response(state, "active")
}

fn drain(state: &AppState) -> HttpResponse {
    crate::deployment_retirement::begin();
    let active = state.inference_admission.quiesce();
    state.generation.drain();
    response(state, "draining", active)
}

fn state_response(state: &AppState, status: &str) -> HttpResponse {
    let (active, _) = state.inference_admission.snapshot();
    response(state, status, active)
}

fn response(state: &AppState, status: &str, active: usize) -> HttpResponse {
    let (slot, serving, background, control_writes) = state.generation.snapshot();
    let blocking = match crate::batches::blocking_calls(&state.db) {
        Ok(count) => count,
        Err(error) => {
            return HttpResponse::error(503, format!("batch quiescence unknown: {error}"));
        }
    };
    HttpResponse::json(
        200,
        object([
            ("ok", Json::Bool(true)),
            ("status", Json::string(status)),
            ("slot", Json::string(slot)),
            ("active", Json::number(active)),
            ("blocking_batch_calls", Json::number(blocking)),
            ("serving", Json::Bool(serving)),
            ("background", Json::Bool(background)),
            ("control_writes", Json::Bool(control_writes)),
        ]),
    )
}
