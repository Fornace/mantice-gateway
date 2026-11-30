use super::*;

impl ResponsesChatStream {
    pub(super) fn fail(&mut self, event: &Json, output: &mut String) {
        let error =
            upstream_event_error::from_event(event).expect("failure event must yield an error");
        self.failed = Some(upstream_event_error::encode(error));
        if crate::responses_incomplete::is_policy_failure(event) {
            output.push_str(&String::from_utf8_lossy(
                &Self::error_terminal_stream_with_code(
                    &self.model,
                    "error",
                    "content_policy_violation",
                    "upstream response incomplete: content_filter",
                ),
            ));
            self.finished = true;
            return;
        }
        if !self.saw_content {
            // Leave the response uncommitted so normal rejection routing owns it.
            return;
        }
        self.emit_failure(output);
        self.emit_finish(output, "error");
        output.push_str("data: [DONE]\n\n");
        self.finished = true;
    }

    pub(super) fn emit_failure(&self, output: &mut String) {
        let raw = self.failed.as_deref().expect("failure required");
        if let Ok(envelope) = Json::parse(raw.as_bytes())
            && let Some(error) = upstream_event_error::from_event(&envelope)
        {
            output.push_str(&error_frame(
                upstream_event_error::code(&error),
                upstream_event_error::message(&error),
            ));
        } else {
            // Locally detected truncation has no upstream error envelope.
            output.push_str(&error_frame("upstream_stream_truncated", raw));
        }
    }
}
