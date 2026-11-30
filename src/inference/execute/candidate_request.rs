//! Assemble one candidate's production request before claiming its route.
use super::*;

pub(super) struct Input<'a> {
    pub state: &'a AppState,
    pub principal: &'a ApiPrincipal,
    pub config: &'a ProviderConfig,
    pub candidate: &'a Candidate,
    pub shape: ClientShape,
    pub model: &'a str,
    pub body: Option<&'a Json>,
    pub native: Option<&'a Json>,
    pub client_anthropic_beta: Option<&'a str>,
    pub systemone_headers: &'a [(String, String)],
    pub session_key: Option<&'a str>,
    pub signature_scope: Option<&'a str>,
    pub multipart_content_type: Option<&'a Result<String, String>>,
    pub path: &'a str,
    pub request_body: &'a [u8],
    pub trace: &'a live_events::trace::Trace<'a>,
    pub attempt: u64,
    pub started: Instant,
}

type Prepared = Result<(PreparedRequest, Option<response_jobs::Context>), String>;

pub(super) fn prepare(input: Input<'_>) -> Result<Prepared, HttpResponse> {
    let chat_adapter = input.shape == ClientShape::OpenAiCompletion
        && model_group_mode(input.state, &input.candidate.group).is_some_and(|mode| mode == "chat");
    let result = prepare::with_job_ownership(
        input.state,
        input.principal,
        prepare::CandidateRequest {
            config: input.config,
            candidate: input.candidate,
            shape: input.shape,
            model: input.model,
            body: input.body,
            native: input.native,
            client_anthropic_beta: input.client_anthropic_beta,
            chat_adapter,
            session_key: input.session_key,
            signature_scope: input.signature_scope,
            multipart_content_type: input.multipart_content_type,
            path: input.path,
            request_body: input.request_body,
        },
    );
    match result {
        Ok((mut prepared, job)) => {
            if input.shape == ClientShape::SystemOne {
                systemone::forward_headers(&mut prepared, input.systemone_headers);
            }
            gemini_images::budget::check(&prepared, input.body)?;
            if let Some(body) = input.body {
                if let Err(error) =
                    routing::image_admission::check(input.candidate, &prepared, body)
                {
                    input.trace.note(
                        input.candidate,
                        input.model,
                        "image_admission_failed",
                        0,
                        &error,
                    );
                    return Ok(Err(error));
                }
            }
            if batches::context::current().is_some_and(|scope| scope.prefer)
                && batches::context::native_route(input.candidate)
            {
                batches::context::defer(input.candidate.clone(), prepared);
                return Err(HttpResponse::json(
                    202,
                    object([("mantice_batch_deferred", Json::Bool(true))]),
                ));
            }
            Ok(Ok((prepared, job)))
        }
        Err(error) => match error.into_message() {
            Ok(message) => {
                input.trace.note(
                    input.candidate,
                    input.model,
                    "preparation_failed",
                    0,
                    &message,
                );
                input.trace.skipped(
                    input.candidate,
                    input.model,
                    input.attempt,
                    "request_preparation_failed",
                );
                if input.config.kind == "fal" && input.model == IDEOGRAM_EDIT_MODEL {
                    let mut response = HttpResponse::error(400, &message);
                    response
                        .headers
                        .push(("x-should-retry".into(), "false".into()));
                    return Err(response);
                }
                Ok(Err(message))
            }
            Err(response) => Err(prepare::storage_failed(
                input.trace,
                input.started,
                response,
            )),
        },
    }
}
