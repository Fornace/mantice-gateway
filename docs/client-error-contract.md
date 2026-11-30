---
date: 2026-09-02
author: mantice (pi session)
status: implemented design. Supersedes the tentative directions in client-error-contract-brief.md.
---

# The gateway error contract for context recovery

Answer to `docs/client-error-contract-brief.md` (c0d2b8a). Every claim about
client behavior below was verified against the installed sources on
2026-09-02, not against the brief:

- pi 0.84.x: `pi-ai/dist/utils/overflow.js`, `utils/retry.js`,
  `utils/provider-retry.js`, `utils/error-body.js`, `openai/core/error.js`,
  `pi-coding-agent/dist/core/agent-session.js` (lines 1628-1706, 2279+),
  `dist/core/settings-manager.js`, `dist/core/sdk.js`.
- codex: github.com/openai/codex @ main (blobless clone, 2026-09-02):
  `codex-rs/codex-api/src/sse/responses.rs` (703), `codex-api/src/error.rs`,
  `codex-api/src/api_bridge.rs`, `protocol/src/error.rs` (371),
  `core/src/session/turn.rs` (1447), `core/src/compact_model_fallback.rs`.

## How the clients actually classify our errors (verified)

pi, per failing turn, in order:

1. The openai SDK turns our HTTP error into
   `message = "<status> <error.message>"` and keeps the parsed body object.
2. pi-ai composes `errorMessage = "<status>: <JSON body>"` (error-body.js).
   The whole body text is what every regex sees.
3. Provider-level retry (provider-retry.js): keys on STATUS only
   (408/409/429/>=500 retry; `x-should-retry` overrides). Defaults to 0
   retries today, so text is what matters.
4. Agent-level retry (agent-session.js `_handlePostAgentRun`):
   `isRetryableAssistantError` runs BEFORE `_checkCompaction`. Its pattern
   list contains bare substrings `429 500 502 503 504 524`, `rate.?limit`,
   `timeout`, `overloaded`, ... matched anywhere in the composed text.
5. Compaction: `isContextOverflow` pattern table (25+ phrases) on the same
   text; then drop turn, compact, retry once.

codex: `error.code == "context_length_exceeded"` in a `response.failed` SSE
event maps to `ContextWindowExceeded` (auto-compact path, not retried as
transient). Plain HTTP errors: 400 becomes `InvalidRequest(body)` (feeds
model-downship retry), 429 `usage_limit_reached` with `resets_at`, 503
becomes `UnexpectedStatus` (retryable). Claude Code: Anthropic phrasing
("prompt is too long", `request_too_large`).

## Adversarial findings that changed the brief's plan

A1. **Retry shadows compaction, and the retryable table matches bare digit
runs.** A token count like 429760 inside the error body matches `429` and
sends pi into up to 3 backoff retries (2s/4s/8s default) before compaction
fires. Any 6-7 digit number has roughly a 2-3% chance of containing one of
the six status digit-runs. We accept this: the degradation is bounded (~14s
one-time) and mangling honest numbers to dodge substrings would be worse.
Recorded here so nobody "fixes" the numbers later.

A2. **Status choice is constrained by status-keyed retry, not by the pattern
table.** Size rejections must never be 5xx (SDK- and pi-ai-level retry would
loop them): token limit -> 400, byte limit -> 413. Availability stays 503
(retry is correct), unknown model becomes 404 (today it is 503 "no healthy
provider", which makes clients retry a typo forever). OpenRouter's
404-for-size is rejected: codex maps 404 to retryable `UnexpectedStatus`.

A3. **Compatibility is request-specific, never a property of the group.** A
heterogeneous group normally contains routes with different API shapes,
buffered/streaming support, tool support, and context windows. Selection now
partitions every configured route into exactly one of: configuration error,
request-incompatible, request-compatible but unavailable, or eligible. A 503
is legal only when at least one route passed the request contract and every
such route is unavailable. Generic chain diagnostics cannot establish that
fact and are not used for request errors.

For context, the bytes/4 estimate can disagree with provider tokenizers, so a
route is incompatible only when `estimate > max_input_limit * 21/20`. Marginal
requests still reach a real provider tokenizer and are caught by the terminal
contract (A4). The maximum reported in a context error is taken only across
routes that already passed this request's shape and feature requirements.

A4. **The biggest miss was terminal collapse.** When every candidate fails
with a context miss, `routes_exhausted` returns 502 "all providers failed"
with the last upstream body. The exact signal ("too big for every route")
is discarded. The loop already knows every attempt context-missed; it now
returns the 400 size contract with real numbers instead.

A5. **`effective_context_window` is reported, but `context_window` stays the
chain ceiling.** Advertised `context_window` = max across enabled routes
(what the group serves at full health; routing context-ranks big requests
onto fitting routes, so this is the truthful ceiling, and it must not flap
with breaker state). New `effective_context_window` = max across enabled AND
currently available routes (honest "right now" number for structured
clients; omitted when every route is quarantined so clients fall back).
Min-across-routes was rejected: it would permanently advertise a 9-route
1M group as 256K because one small fallback route exists.

A6. **Quota/availability vocabulary discipline.** `no_route_available`
bodies never contain "context", "length", "too large", "token limit", or
"rate limit" (pi's NON_OVERFLOW + our invariant). Its
`compatible_routes`/`unavailable_routes` facts come from the request-specific
partition; incompatible healthy routes are never counted as unavailable.
Circuits carry a failure class. `retry_after_seconds` plus `Retry-After` means
the earliest honest recovery of a transient route or a trusted provider reset;
an unknown quota reset exposes only `probe_after_seconds`. The probe cadence is
never represented as quota recovery. pi-ai provider retry (when enabled) caps
provider-requested delays at 60s and throws above that, while
`quota_reset_at` preserves a trusted absolute reset for durable clients. When
every unavailable compatible route is quota-class, the aggregate message says
`quota exceeded`, pi's truthful non-retryable quota signal; mixed/transient
availability remains retryable.

A7. **The gateway's own byte-cap 413 and the edge 413 now speak the
contract.** "request body too large" matched nothing; the body cap is a
size failure and compacting shrinks bytes too. The edge nginx error_page
413 JSON carries `code: request_too_large`.

A8. **Delivery mismatch is bridgeable; semantic mismatch is not.** Each
candidate carries a native, buffered-to-stream, or stream-to-buffered delivery
strategy. Native routes rank first. The gateway forces the upstream delivery
mode, synthesizes or aggregates the client protocol, and preserves function
calls. Tools, vision, and context are operator concerns, not pre-flight
gates: routes are attempted in operator priority order and real upstream
rejections drive reactive failover through the group fallback chain. Only
physical impossibilities (missing provider, protocol shape, unbridgeable
stream/buffer) are excluded before the first attempt. Stock CLIs need no plugin.

## The contract

All gateway-origin errors share `{"error": {"message", "type", "code",
"details"?}}`. Codes:

| Condition | Status | code | type | Extra |
| --- | --- | --- | --- | --- |
| input tokens exceed every route's advertised limit (early reject, or every attempt context-missed) | 400 | `context_length_exceeded` | `invalid_request_error` | details: `input_tokens`, `max_input_tokens` |
| request body exceeds byte cap (gateway 16MB default, edge nginx) | 413 | `request_too_large` | `request_too_large` | details: `body_bytes`, `max_body_bytes` |
| incomplete HTTP intake exceeds header/body deadline or idle timeout | 408 | `request_timeout` | `gateway_error` | details: `retryable: true`, `upstream_started: false`; `Retry-After: 1` |
| group known, no route satisfies this request's shape/features/context requirements | 400 | `no_compatible_route` | `invalid_request_error` | details: `configured_routes`, `incompatible_routes`, per-requirement counts |
| at least one route satisfies the request, but every compatible route is disabled/quarantined/probe-inflight | 503 | `no_route_available` | `gateway_error` | details: route counts, `failure_classes`, honest `retry_after_seconds`/`quota_reset_at`, or separate `probe_after_seconds`; `Retry-After` only with honest retry seconds |
| route plan cannot be evaluated because runtime provider configuration is missing | 500 | `route_configuration_error` | `gateway_error` | details: `configured_routes`, `configuration_error_routes` |
| group unknown to the registry | 404 | `model_not_found` | `invalid_request_error` | details: `model` |
| unknown path | 404 | `unknown_route` | `gateway_error` | |
| providers failed for other reasons | 502 | `upstream_failed` | `gateway_error` | message carries the last upstream error prefix |
| upstream policy refusal | 400 | `content_policy_violation` | `invalid_request_error` | details: `policy_evidence`, `retryable: false`, allowlisted `provider_error_code` when recognized |
| every attempted route refused the request's non-text content parts, and no describer could bridge it | 400 | `unsupported_content_modality` | `invalid_request_error` | details: `modality`, `retryable: false`, `attempted_routes`, `last_upstream_error`, `models_reading_modality` when any are reachable |

Policy evidence is diagnostic, not a retry instruction. Only documented fixed
codes are copied; arbitrary provider codes, bodies and prompt echoes are not.
The message distinguishes recognized codes from heuristic classification and
does not identify an input/output trigger. A committed policy-error stream uses
the same safe message. This does not override provider policies or resume clients.

Intake timeouts happen before inference/quota admission. The caller must resend
the incomplete request on a new connection; the server cannot reconstruct bytes
it never received. The timeout code is not evidence of a context-size limit and
does not authorize compaction. Persistent slow uploads may require adjusting
the finite `REQUEST_*_TIMEOUT_MS` settings documented in README.

Size message (three detector-anchored sentences; each matches a different
family in pi's table, Claude Code, and OpenRouter/LiteLLM-style forks):

```
prompt is too long: {input} tokens > {max} maximum. Your input exceeds the
context window of this model. This endpoint's maximum context length is
{max} tokens. However, you requested about {input} tokens.
```

`code: "context_length_exceeded"` is the exact string codex's SSE classifier
and pi's generic pattern both key on.

## A9 (2026-09-14). Modality exhaustion needed the same treatment as A4

A3 says a heterogeneous group normally mixes routes with different features.
Vision is one of them, and the group's `/v1/models` row advertises image input
when *any* enabled route reads images. Two things then went wrong for a request
that actually carried one.

Selection never looked at the request's content, so an image was spent on
whichever route sat at priority 0. When that route was text-only the upload was
guaranteed to fail, and the whole transcript was sent again for the next
candidate. Selection still must not *exclude* a route on card evidence (`e17c9f4`
is why), so the fix ranks instead: `routing::rank_for_content` puts vision-carded
routes first, within the operator's fallback order, only when the request carries
non-text parts. Ordering a route last costs latency; dropping it costs
availability, which is the trade this document already made.

And exhaustion returned the upstream's own rejection verbatim, which for z.ai is
`{"code":"1210","message":"messages.content.type is invalid, allowed values:
['text']"}`. Verified against the installed pi-ai matchers, that string is inert:
`isContextOverflow` false, `isRetryableAssistantError` false. It is not a contract,
it is a dead turn — an agent handed a screenshot simply stopped. So modality joins
context and policy as a tallied miss with its own terminal, and the provider's
wording moves into `details.last_upstream_error` rather than being the message.
This narrows the "exhaustion returns the upstream's own rejection" rule exactly
as A4 narrowed it for size: only for rejections no client can classify.

The terminal fires only when **every** attempted route missed on modality. A
request where one route refused the content and another was out of quota is an
availability story and keeps the existing `upstream_failed` chain with its
per-route diagnosis; claiming "no route reads images" there would be the
plausible-looking wrong answer this gateway exists to avoid.

## A10 (2026-09-14). A refusal does not clear the transcript

A9's terminal is correct and still insufficient, because the client keeps the
content. pi resends its whole transcript every turn, so a screenshot that no
route can read ends the *session*, not just the turn: turn 1 refuses, and so
does every turn after it. That is why the observed failure was two dead turns
in a row, the second of which only said "use vision model".

So exhaustion now has one more move before the refusal. `modality_bridge` asks
a model that can read the content to describe it, substitutes the description
as text, and retries the same route. The answer carries
`X-Mantice-Modality-Bridged`, and the substituted text tells the model in its
own transcript that it is reading a second-hand description — so the model says
so rather than inventing a perception, and the refusal above is what happens
only when no describer is reachable or a bound is hit. See
`docs/modality-bridge.md`.

`details.modality` is now the kinds that were refused ("image", "image and
audio"), because the same contract covers audio, video and opaque documents.

## Verification

- `src/tests/error_contract.rs`: vocabulary discipline (503 body matches no
  overflow phrase; overflow bodies carry all three phrasings and real
  numbers), status/code/details shapes, unknown-model 404, quarantined-503
  retry math, early-reject slack boundary, all-context-miss terminal 400,
  `/v1/models` effective window healthy vs degraded.
- `src/tests/route_requirements.rs`: disjoint route-plan partitioning,
  heterogeneous context/tool mismatch -> 400, and proof that a 503 counts
  only compatible unavailable routes.
- `deploy/host/verify-client-contract.mjs`: runs the real installed
  `isContextOverflow` and `isRetryableAssistantError` from pi-ai against the
  exact error strings this gateway emits (both openai-SDK and raw
  compositions). Proves: overflow errors compact, availability errors wait,
  unknown-model errors fail fast.
- `deploy/host/verify-gateway-contract-e2e.sh`: real process proof for bounded
  transient waits, immediate quota failure, worker capacity, Responses
  `response.failed`, and both delivery bridges with tool calls.
