//! Lossless-enough aggregation for streaming-only OpenAI-compatible routes.
//! Text, usage, and function-call deltas become the corresponding buffered API body.

use crate::*;
mod completion;
pub(super) use completion::failure_response;
mod events;
use events::data_events;

mod chat;
mod extensions;
mod responses;

pub(super) fn buffer_sse(
    prepared: &PreparedRequest,
    shape: ClientShape,
    model: &str,
    mut response: CurlResponse,
) -> Result<CurlResponse, upstream_http::Error> {
    if !(200..300).contains(&response.status)
        || !response
            .content_type
            .to_ascii_lowercase()
            .contains("text/event-stream")
    {
        return Ok(response);
    }
    let api = provider_adapters::upstream_api(prepared, shape);
    let body = provider_adapters::adapt_sse_body(
        &response.body,
        provider_adapters::for_prepared(prepared),
        &api,
    );
    if let Some(mut failure) = completion::failure_response(&prepared.body, &body) {
        failure.wire = response.wire;
        if let Ok(mut value) = Json::parse(&failure.body) {
            retain_usage(&mut value, &body);
            failure.body = value.encode().into_bytes();
        }
        return Ok(failure);
    }
    let value = if shape == ClientShape::OpenAiResponses && api == "openai-responses" {
        responses::body(&body, model)
    } else {
        chat::body(&body, model, &prepared.body)
    };
    let value = match value {
        Ok(value) => value,
        Err(message) => {
            response.status = 502;
            response.content_type = "application/json".into();
            let mut error = object([(
                "error",
                object([
                    ("code", Json::string("upstream_invalid_completion_stream")),
                    ("message", Json::string(message)),
                ]),
            )]);
            retain_usage(&mut error, &body);
            response.body = error.encode().into_bytes();
            return Ok(response);
        }
    };
    response.content_type = "application/json".to_string();
    response.body = value.encode().into_bytes();
    Ok(response)
}

#[cfg(test)]
mod tests;

fn retain_usage(value: &mut Json, body: &[u8]) {
    if let Json::Object(fields) = value {
        for event in data_events(body) {
            if let Some(usage) = event
                .get("usage")
                .or_else(|| event.get("response").and_then(|r| r.get("usage")))
                && usage.as_object().is_some()
            {
                fields.insert("usage".into(), usage.clone());
            }
        }
    }
}

#[cfg(test)]
mod responses_tests;
