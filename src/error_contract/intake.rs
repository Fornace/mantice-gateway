//! Intake is incomplete: retry the upload, never compact or blame a provider.
use super::*;

/// Only for sockets rejected before parsing or dispatching any request.
/// A generic upstream 503 must never receive this admission proof.
#[derive(Clone, Copy)]
pub(crate) enum ConnectionRejection {
    Draining,
    Quiescing,
    WorkerPoolUnavailable,
    WorkerCapacityFull,
    WorkerQueueFull,
}

impl ConnectionRejection {
    pub(crate) fn response(self) -> HttpResponse {
        let (code, message) = match self {
            Self::Draining => ("gateway_draining", "service unavailable: gateway draining"),
            Self::Quiescing => (
                "gateway_quiescing",
                "service unavailable: gateway quiescing for deployment",
            ),
            Self::WorkerPoolUnavailable => (
                "worker_pool_unavailable",
                "service unavailable: worker pool unavailable",
            ),
            Self::WorkerCapacityFull => (
                "worker_capacity_unavailable",
                "service unavailable: worker capacity full",
            ),
            Self::WorkerQueueFull => (
                "worker_capacity_unavailable",
                "service unavailable: worker queue full",
            ),
        };
        intake_error(503, code, message)
    }
}

fn intake_error(status: u16, code: &str, message: &str) -> HttpResponse {
    let mut response = contract_error(
        status,
        message,
        "gateway_error",
        code,
        Some(object([
            ("retryable", Json::Bool(true)),
            ("upstream_started", Json::Bool(false)),
        ])),
    );
    response.headers.push(("Retry-After".into(), "1".into()));
    response
        .headers
        .push(("X-Mantice-Admission".into(), "not-started-v1".into()));
    response
}

pub(crate) fn request_timeout_error(message: &str) -> HttpResponse {
    let mut response = contract_error(
        408,
        message,
        "gateway_error",
        "request_timeout",
        Some(object([
            ("retryable", Json::Bool(true)),
            ("upstream_started", Json::Bool(false)),
        ])),
    );
    response.headers.push(("Retry-After".into(), "1".into()));
    response
}
