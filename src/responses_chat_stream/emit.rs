use super::*;

impl ResponsesChatStream {
    pub(super) fn emit_delta(&mut self, output: &mut String, mut delta: Json) {
        if !self.role_sent {
            if let Json::Object(fields) = &mut delta {
                fields.insert("role".to_string(), Json::string("assistant"));
            }
            self.role_sent = true;
        }
        let chunk = object([
            ("id", Json::string(self.id.clone())),
            ("object", Json::string("chat.completion.chunk")),
            ("model", Json::string(self.model.clone())),
            (
                "choices",
                Json::Array(vec![object([
                    ("index", Json::number(0)),
                    ("delta", delta),
                    ("finish_reason", Json::Null),
                ])]),
            ),
        ]);
        output.push_str("data: ");
        output.push_str(&chunk.encode());
        output.push_str("\n\n");
    }

    pub(super) fn start_tool_call(&mut self, event: &Json, output: &mut String) {
        let Some(item) = event.get("item") else {
            return;
        };
        if item.get("type").and_then(Json::as_str) != Some("function_call") {
            return;
        }
        let output_index = event
            .get("output_index")
            .and_then(Json::as_u64)
            .unwrap_or(0);
        if self.tool_calls.contains_key(&output_index) {
            return;
        }
        let index = self.tool_calls.len();
        self.tool_calls.insert(
            output_index,
            ToolCallState {
                index,
                arguments_sent: 0,
            },
        );
        self.saw_content = true;
        self.saw_tool_calls = true;
        let call = object([
            ("index", Json::number(index as u64)),
            (
                "id",
                item.get("call_id")
                    .cloned()
                    .unwrap_or_else(|| Json::string("")),
            ),
            ("type", Json::string("function")),
            (
                "function",
                object([
                    (
                        "name",
                        item.get("name")
                            .cloned()
                            .unwrap_or_else(|| Json::string("")),
                    ),
                    ("arguments", Json::string("")),
                ]),
            ),
        ]);
        self.emit_delta(output, object([("tool_calls", Json::Array(vec![call]))]));
    }

    pub(super) fn emit_arguments_delta(&mut self, event: &Json, delta: &str, output: &mut String) {
        let output_index = event
            .get("output_index")
            .and_then(Json::as_u64)
            .unwrap_or(0);
        let Some(state) = self.tool_calls.get_mut(&output_index) else {
            return;
        };
        state.arguments_sent += delta.len();
        let index = state.index;
        self.saw_content = true;
        self.emit_tool_arguments(output, index, delta);
    }

    pub(super) fn finish_tool_call(&mut self, event: &Json, arguments: &str, output: &mut String) {
        let output_index = event
            .get("output_index")
            .and_then(Json::as_u64)
            .unwrap_or(0);
        let Some(state) = self.tool_calls.get_mut(&output_index) else {
            return;
        };
        let suffix = if arguments.len() > state.arguments_sent
            && arguments.starts_with(&arguments[..state.arguments_sent])
        {
            &arguments[state.arguments_sent..]
        } else {
            ""
        };
        let index = state.index;
        state.arguments_sent = arguments.len();
        if !suffix.is_empty() {
            self.emit_tool_arguments(output, index, suffix);
        }
    }

    fn emit_tool_arguments(&mut self, output: &mut String, index: usize, delta: &str) {
        let call = object([
            ("index", Json::number(index as u64)),
            ("function", object([("arguments", Json::string(delta))])),
        ]);
        self.emit_delta(output, object([("tool_calls", Json::Array(vec![call]))]));
    }

    pub(super) fn emit_finish(&mut self, output: &mut String, reason: &str) {
        let chunk = object([
            ("id", Json::string(self.id.clone())),
            ("object", Json::string("chat.completion.chunk")),
            ("model", Json::string(self.model.clone())),
            (
                "choices",
                Json::Array(vec![object([
                    ("index", Json::number(0)),
                    ("delta", object([] as [(&str, Json); 0])),
                    ("finish_reason", Json::string(reason)),
                ])]),
            ),
        ]);
        output.push_str("data: ");
        output.push_str(&chunk.encode());
        output.push_str("\n\n");
    }

    pub(super) fn emit_usage(&mut self, output: &mut String, usage: &Json) {
        let cache_usage = usage::from_responses_usage(usage);
        let input = cache_usage.input_tokens;
        let output_tokens = cache_usage.output_tokens;
        let chunk = object([
            ("id", Json::string(self.id.clone())),
            ("object", Json::string("chat.completion.chunk")),
            ("model", Json::string(self.model.clone())),
            ("choices", Json::Array(Vec::new())),
            (
                "usage",
                object([
                    ("prompt_tokens", Json::number(input)),
                    ("prompt_tokens_details", usage::chat_details(&cache_usage)),
                    (
                        "completion_tokens_details",
                        usage::chat_output_details(&cache_usage),
                    ),
                    ("completion_tokens", Json::number(output_tokens)),
                    ("total_tokens", Json::number(input + output_tokens)),
                ]),
            ),
        ]);
        output.push_str("data: ");
        output.push_str(&chunk.encode());
        output.push_str("\n\n");
    }
}
