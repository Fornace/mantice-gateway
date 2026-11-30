# Session-scoped cache continuity

Updated 2026-10-16. Active sessions retain their last fully successful
provider/account/model while it remains eligible. New sessions follow current
priorities. This supersedes failure-only, fixed-window and same-tier recovery.
The explicit session wire contract below remains unchanged.

## Explicit identity wire contract

New `X-Mantice-Session-ID` is a gateway-owned singleton header, independent of
all cache-affinity headers and request bodies. Values are case-sensitive opaque
tokens of 1–128 ASCII letters, digits, hyphens, underscores, dots or colons.
Leading/trailing HTTP space/tab is ignored. Header names are case-insensitive.
Generate one random ID per conversation and retain it through compaction;
do not reuse a shared constant or generate one per HTTP attempt.

Duplicate field lines (even identical values), combined comma lists, invalid
values and absence produce no session scope. Legacy session/cache headers are
not aliases for this contract. Their existing cache semantics are unchanged.
The HTTP reader preserves duplicates of this new header as a combined value
so they cannot silently become last-value-wins.

Currently only admitted API-token requests have an isolation principal here.
Anonymous, admin-token and browser-cookie requests produce no scope; adding
stable principals for those admission modes remains work, not an anonymous
fallback. Scope is HMAC-SHA256 keyed by the admitted credential hash over a
versioned JSON identity containing the requested route and explicit session ID.
Neither raw session ID nor credential hash is added to diagnostics.

The optional `session_scope` event field is a 64-character digest or empty.
It correlates start, plans, attempts and terminal receipts. In 71722b3 this
was diagnostics only. The follow-up adds the recovery behavior below. The
installed pi-mantice5c8011d hook sends it on ordinary Mantice/Pi agent requests;
direct custom compaction subrequests supply it separately through SDK options.
Other clients and Pi default/branch-summary paths are not covered by that hook.

## Success-bound continuity

Every fully successful attempt may establish or renew the preference for its
explicit authenticated session. Failed/refused, incomplete, truncated, cancelled
or client-write-failed attempts cannot bind. A failed first attempt does not
poison a later independent success. Buffered completion checks the requested
choice count, stop reasons and visible output. The streamed witness consumes
actual delivered SSE bytes, checks successful terminals for all requested
choices, and retains only incremental framing and completion flags.

The preferred destination leads the current eligible candidate plan even when
its priority changes or another tier recovers. Other candidates retain their
relative order. Selection, authorization, request compatibility and route-circuit
admission still apply; preferences never recreate an excluded candidate. Current
endpoint/account/model/adapter/parameter consistency is rechecked at dispatch
and before saving a completed turn. Priority, weight and unrelated routing
changes do not invalidate the preference.

SQLite keeps the existing four-digest row and expiry per scope, with a 4,096-row
cap. The legacy `registry` column now holds a versioned per-destination
configuration digest, not the global routing revision. Proven OAuth account
namespaces survive routine token refresh; without a namespace, credential
changes conservatively invalidate warmth. The expiry is 20 idle minutes,
renewed at successful completion. Conditional revision updates prevent stale
concurrent completions replacing a newer preference, including across overlapping
processes. A request that crosses idle expiry may renew the row it observed,
but cannot resurrect a deleted or superseded row. A new binding can replace an
expired row, not an active one.

Preference-load failures return an explicit error before dispatch. Save failures
are logged and do not turn an already delivered completion into a failure.
Actual HTTP verification with two production Sol accounts retained an active
account through priority promotion, placed a new session on the new leader,
failed over after disable and retained the replacement after re-enable. The
repeated same-account prompt reported 2,688/2,829 cached tokens; cache retention
itself remains provider-owned.

## Identity is not cache affinity

`src/sticky_routing.rs::session_affinity_key` uses an explicit cache-affinity
header when present and otherwise derives a conversation anchor. That key is
independent from `SessionScope`: two sessions with identical opening content
and the same credential/model can share content affinity. Do not reuse it for
session-local failure state. Explicit `X-Mantice-Session-ID` provides the
separate authenticated continuity boundary.

Installed Pi client: pi-ai0.84.4, api/openai-completions.js lines547–590.
It sends session-affinity headers only when a sessionId exists AND
compat.sendSessionAffinityHeaders is enabled. Its detected default is false.
Cache retention none suppresses cacheSessionId before this helper is called.
The previously installed pi-mantice1.0.0 checkout00471d59bdea1d2cbf0567bc36f02ae931312723
does not enable that compatibility flag in extensions/mantice-models.ts.
This is installed-source evidence, not a capture of the incident's HTTP headers;
runtime extensions/options may override defaults. Supported `pi install` now
pins the local package to5c8011dcd6914823bfcd75f6024f4f6f2f1d232e. Its explicit
header hook is independent of Pi optional affinity behavior. Source/installed
wire and recovery fixtures pass. Direct real SDK transport with cacheRetention:
none preserves one canonical header and omits prompt_cache_key. Full Pi RPC
prompt/compact/prompt/compact/prompt verifies route-scoped preference through
custom compaction; installed extension passes and old75bdb3b fails its negative
control. This does not prove every client's cache mode or every summary path.

Gateway CI fixture now pins client3d80808 with exact Pi0.85.1. Both gateway
profiles pass real RPC abort during manual compaction, no saved cancelled
summary and successful next prompt. Pi0.84.4 failed that cancellation test;
released0.85.1 fixes abort delivery to the compaction controller. Global/local
running clients remain on their existing runtime until safe-boundary rollout.
Buffered explicit error preservation and confirmed-refusal termination deployed
in8aaa2fe; service failures retain eligible recovery, confirmed refusals end the
candidate loop rather than replaying to another destination.

## Required behavior

1. Use a separate, explicitly supplied stable conversation/session identifier,
   scoped to authenticated identity and the requested route. Store only its
   scoped hash. Do not use API key alone, request ID, opening text, prompt cache
   key, or a shared anonymous identity as a session-isolation boundary.
2. Missing, ambiguous, or conflicting session identifiers must not silently
   group unrelated clients. Preserve ordinary request-local behavior when a
   reliable session scope is unavailable. Define deterministic header precedence
   or conflict handling; current HashMap iteration is not a precedence contract.
3. Non-policy failures may drive bounded session-local recovery, preserving
   the complete request content. Never switch after committing response bytes,
   duplicate tool execution, silently drop images, or treat a truncated stream
   as successful completion.
4. A confirmed moderation refusal must not create a session reroute intended
   to obtain acceptance of the same refused content elsewhere. Ambiguous errors
   require accurate classification, not speculative moderation bypass.
5. Session preference must remain subordinate to authorization, enabled routes,
   current provider configuration and request compatibility. No live registry
   rewrite and no global provider quarantine for one session's content mismatch.
   Genuine provider-wide quota/outage evidence remains separately classified.
6. Bound state by count, bytes and expiry. Define recovery after client restart,
   gateway restart and overlapping deployment generations. In-memory-only
   stickiness cannot establish multi-month continuity across releases.
7. A client contract must expose a stable ID independently of prompt-cache
   settings. Verify actual outgoing headers using a local transport fixture;
   do not assume every linked client sends Pi's optional affinity headers.

## Evidence required before shipping

- Two sessions with identical prompts and one API credential remain isolated.
- Appended messages and compaction preserve an explicit session identity.
- Different credentials/routes cannot inherit another session's preference.
- Missing/conflicting identifiers do not poison any shared session state.
- A non-policy failure can recover with full content while another session's
  operator route order is unchanged.
- Confirmed policy errors do not trigger the session-recovery mechanism.
- Streaming cancellation/partial output never causes duplicate completion.
- Expired state, route removal/configuration changes, simultaneous turns and
  two live gateway generations remain deterministic and bounded.
- Real client transport tests cover cache retention none and explicit IDs.

These remain acceptance requirements toward the active gateway-continuity goal,
not a replacement for broad provider, deployment and long-running reliability
verification. The initial implementation does not establish completion of all
requirements above or automatic recovery for clients without an explicit ID.
