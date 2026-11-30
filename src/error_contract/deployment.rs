//! Retirement failures are availability errors, never admission or provider-health evidence.
use super::*;

pub(crate) const CODE: &str = "deployment_interrupted";
pub(crate) const MESSAGE: &str = "service unavailable: gateway deployment interrupted the request; retry on the active generation";

pub(crate) fn details(upstream_started: Option<bool>) -> Json {
    object([
        ("retryable", Json::Bool(true)),
        (
            "upstream_started",
            upstream_started.map(Json::Bool).unwrap_or(Json::Null),
        ),
    ])
}

pub(crate) fn response(upstream_started: Option<bool>) -> HttpResponse {
    let mut response = contract_error(
        503,
        MESSAGE,
        "gateway_error",
        CODE,
        Some(details(upstream_started)),
    );
    response.headers.push(("Retry-After".into(), "1".into()));
    response
}

pub(crate) fn terminal(shape: ClientShape, model: &str, upstream_started: Option<bool>) -> Vec<u8> {
    match shape {
        ClientShape::OpenAiResponses => responses_failed_event_body(
            "server_error",
            CODE,
            MESSAGE,
            Some(details(upstream_started)),
        ),
        ClientShape::Anthropic => format!(
            "event: error\ndata: {}\n\n",
            object([
                ("type", Json::string("error")),
                (
                    "error",
                    object([
                        ("type", Json::string("overloaded_error")),
                        ("code", Json::string(CODE)),
                        ("message", Json::string(MESSAGE)),
                        ("details", details(upstream_started)),
                    ])
                ),
            ])
            .encode(),
        )
        .into_bytes(),
        _ => {
            let response = response(upstream_started);
            let mut bytes = format!(
                "data: {}\n\n",
                String::from_utf8(response.body).expect("owned JSON")
            )
            .into_bytes();
            // finish_reason=error explicitly fails the turn, never stop/success.
            let finish = object([
                ("id", Json::string("gw-deployment-interrupted")),
                ("object", Json::string("chat.completion.chunk")),
                ("model", Json::string(model)),
                (
                    "choices",
                    Json::Array(vec![object([
                        ("index", Json::number(0)),
                        ("delta", Json::Object(Json::object())),
                        ("finish_reason", Json::string("error")),
                    ])]),
                ),
            ]);
            bytes.extend_from_slice(
                format!("data: {}\n\ndata: [DONE]\n\n", finish.encode()).as_bytes(),
            );
            bytes
        }
    }
}

pub(crate) fn deliver(
    started: bool,
    sink: &mut Option<ClientStreamSink<'_>>,
    shape: ClientShape,
    model: &str,
    upstream_started: Option<bool>,
) -> HttpResponse {
    if started {
        if let Some(sink) = sink.as_mut() {
            sink(
                200,
                "text/event-stream",
                &terminal(shape, model, upstream_started),
            );
        }
        HttpResponse {
            status: 0,
            content_type: String::new(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    } else {
        response(upstream_started)
    }
}
