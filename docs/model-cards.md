# Model cards and request normalization

Mantice stores routing configuration in SQLite. A deployment can add a non-forwarded `params.model_card`; it is the authoritative source for that provider/model pair. When absent, Mantice derives a conservative family card from the upstream model identifier.

## Precedence

1. deployment-root parameter: explicit operator policy; overwrites callers;
2. client request value;
3. `params.defaults`: fills only missing non-output fields;
4. `params.model_card.defaults`: fills only missing non-output fields;
5. provider native default.

Mantice never injects `max_tokens`, `max_completion_tokens`, or `max_output_tokens` when a caller omits them. Explicit caller values pass through normal protocol translation. A hard, learned capability limit may still clamp a request only after more capable candidates in the active group have been exhausted.

A deployment `reasoning_effort` is forced policy. A deployment `default_reasoning_effort` fills only when the caller omitted `reasoning`, `reasoning_effort`, `thinking`, and `enable_thinking`.

Do not put `temperature`, `top_p`, `top_k`, penalties, seed, stop, or reasoning settings in a card unless the exact provider/model supports the native parameter.

## Card schema

```json
{
  "limits": {
    "max_input_tokens": 1050000,
    "max_output_tokens": 128000
  },
  "capabilities": {
    "streaming": true,
    "tools": true,
    "structured_output": true,
    "vision": true,
    "reasoning": true,
    "sampling": false
  },
  "parameter_mapping": {
    "max_output_tokens": "max_completion_tokens",
    "reasoning_effort": "reasoning.effort for Responses"
  }
}
```

`limits` are hard routing facts, not desired request values. Mantice combines a card's `max_output_tokens`, legacy `params.capabilities.max_output_tokens`, and learned stricter upstream limits when ranking routes.

## Native parameter normalization

- OpenAI Responses uses `max_output_tokens`; GPT-5 and o-series Chat Completions use `max_completion_tokens`; other OpenAI-compatible Chat routes use `max_tokens`.
- The gateway preserves a caller-provided `reasoning` object when the route uses `default_reasoning_effort`.
- Legacy `/completions` requests are adapted to Chat only for a Chat group; provider-specific reasoning controls are removed from that legacy path.

## Provenance and refresh

Cards identify provider/model facts from official documentation or API metadata. Discovery identifies models but does not establish unsupported capabilities.

References reviewed through 2026-09-08:

- https://developers.openai.com/codex/models
- https://developers.openai.com/api/docs/models/gpt-6-astra
- https://developers.openai.com/api/docs/guides/reasoning
- https://ai.google.dev/api/models
- https://docs.z.ai/guides/llm/glm-5.3
- https://platform.kimi.ai/docs/guide/kimi-k3-quickstart
- https://www.alibabacloud.com/help/en/model-studio/qwen3-8-max
