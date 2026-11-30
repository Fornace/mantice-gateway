# Routing control room assets

This directory is a standalone, dependency-free frontend for Mantice's authenticated routing UI.

## Server wiring

- Serve `index.html` for `GET /routing` with `Content-Type: text/html; charset=utf-8`.
- Serve each sibling asset at `/ui/routing/<filename>` with the correct CSS or JavaScript MIME type.
- Keep these paths same-origin. The module uses the authenticated session for:
  - `GET /admin/routing`
  - `GET /admin/providers`
  - `GET /admin/route-circuits`
  - `GET /admin/live-events?tail=200` as native Server-Sent Events
  - `POST /admin/routing/reset` with the full editable registry plus `if_revision`
- The live endpoint emits named SSE frames: `request_started`, `route_plan`, `attempt_skipped`, `attempt_started`, `attempt_finished`, `failover`, `request_finished`, and `gap`.
- Preserve SSE `id:` values so the browser's `Last-Event-ID` reconnect resumes cleanly. Disable proxy buffering for this endpoint and send a heartbeat before idle timeouts.
- Use `Cache-Control: no-cache` for these unhashed assets. Keep scripts strict, but allow the runtime positioning used by drag ghosts with `default-src 'self'; script-src 'self'; script-src-attr 'none'; style-src 'self'; style-src-attr 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'; form-action 'self'`.

The UI never injects API strings as HTML. Dynamic content is built with DOM nodes and `textContent`.

## Interaction contract

- The control room is always editable. There is no observe/draft mode switch and no manual publish or discard action.
- Each model group persists `auto_optimize`. Missing values default to `false`, so manual operator order is authoritative after upgrades. The UI toggle saves immediately; manual mode uses priority and weight only, while enabled automatic mode restores health, load, and latency scoring. Active route circuits remain the only automatic exclusion in manual mode.
- Each destination is one card carrying provider, upstream model, three labeled operational KPIs from the selected 24-hour range (success rate, average latency, availability/quarantine status), thinking level, and weight. Its model menu has a dedicated provider refresh action. Destructive, enable, and order controls remain visible at every card width.
- Manage routes exposes every model group, including disabled and private groups, plus every alias. Operators can create groups, edit policy, add destinations, retarget aliases, and delete resources with an explicit dependency cascade.
- Changing a provider opens a focused model confirmation with cached and refreshed suggestions. The operator chooses or enters the provider's model; destination priority, weight, costs and params remain unchanged. Provider and model publish together. The separate destination editor retains all advanced fields.
- The route list uses the same public, enabled, non-wildcard group and alias rules as `GET /v1/models`.
- The card has one implementation with responsive density chosen by container queries on the width the tier grants it. Identity, management actions, status, and metrics keep stable groups instead of competing inside one rigid table row.
- A tier with more than one candidate shows a proportional bar of how weight splits live traffic right now, counting only candidates that can actually take a request. Each card carries the accent tone of its own segment, so the bar doubles as the legend, and candidates taking no traffic are named as excluded rather than drawn at zero width.
- Lower-level model facts appear as labeled chips on the selected card. The cross-stage move control stays on every card as a precise alternative to dragging. A quarantine reason is clamped to one line on the card; the inspector keeps the full text.
- Route insights use native `details` disclosure. Suggestions require at least 20 requests and a clear success-rate or latency margin. Suggestions never mutate routing until the operator presses Apply.
- The arena is one numbered execution chain: the resolved root group is stage 1, followed by every fallback group in the same depth-first, de-duplicated order used by the gateway.
- Every stage expands its actual deployment candidates as priority tiers. Copy between stages states that the previous group is exhausted before the next fallback begins; candidates inside a tier remain weight-balanced.
- Tiers are labelled by position (P1, P2, …), never by the stored priority number, and stored priorities are renumbered to a contiguous 0..n on every structural edit. Deleting or moving a candidate out of a tier collapses the hole instead of leaving a gap. Renumbering only ever happens as part of an operator edit; loading a route never rewrites it.
- Priority arrows walk a candidate through the tier order rather than nudging a raw number. A candidate alone in its tier swaps places with the neighbouring tier; a candidate sharing a tier joins the neighbouring one, or splits into a tier of its own when it is already first or last.
- Every tier boundary is an insert point. `+ tier here` adds a destination as a new tier at that exact position and pushes later tiers back; the `+` on a tier header adds a destination that runs in parallel inside it. The dialog states the resulting position in plain language before it is applied.
- Direct fallback stages retain reorder/delete controls. Nested stages are visible in execution order but follow their parent and are not independently reordered from the root route.
- Destinations move between tiers and between stages with Pointer Events, arrow keys, or the per-card stage select. A drag that reaches the viewport edge scrolls the chain, so a stage that is off screen is still a reachable drop target; dropping on the line between two tiers creates a tier there.
- Drop targets are resolved geometrically rather than with `elementFromPoint`, because sticky chrome and the drag ghost can paint above the chain and would otherwise swallow a drop. The ghost clones the actual candidate or stage header, and the source dims while moving.
- Thinking level is per destination, driven by the model card: an always-on model is never offered `Off`, a card without reasoning controls shows none, and the level writes the single canonical `params.reasoning_effort` knob. The gateway translates it per model family and lets it outrank the group's route policy; a caller-supplied effort still does not.
- Fallback groups can be reordered with Pointer Events, arrow keys, or explicit move buttons.
- Dynamically rendered controls set `autocomplete="off"`: browser form-state restoration on reload would otherwise fire `change` and publish a routing edit nobody made.
- Page-level class names stay out of the shared shell namespace. A bare `primary` on the stage element previously inherited the shell's white filled-button style and painted the whole primary group white on hover; `.status` did the same to the availability cell.
- Routing renders keyed DOM reconciliation, so snapshots, health updates,
  and collaborative revisions update existing cards without moving scroll or
  closing a modal. Cards move between tiers intact.
- Add, delete, enable, priority, weight, fallback, button, keyboard, and completed drag edits immediately queue an atomic full-registry publish. Pointer movement never publishes; a completed drop publishes once.
- Writes are serialized with one in-flight request and one bounded, coalesced latest-state slot. Each request uses the last confirmed revision, so overlapping requests cannot race.
- A save request is aborted after 8 seconds and authoritative-state recovery after 5 seconds, preventing a half-open connection from blocking later edits indefinitely.
- The save strip reports Saving, Saved, Conflict, or a rejected change. On failure or stale revision, the UI reloads the authoritative server snapshot and drops unconfirmed edits before accepting another write.
- Validation covers every enabled group, alias target, deployment reference, fallback target, and newly cyclic fallback edge before publish. Existing fallback-cycle edges remain grandfathered for harmless edits.
- `GET /admin/routing` omits provider credential objects. A full-registry write restores credentials from the server-side current registry before its revision-guarded transaction, and the routing document plus `auto_version_bump` setting commit together.
- A `route` URL parameter prefers an exact route name before falling back to the first route that resolves to that target.
- Live traffic uses bounded border pulses on the route, stage, and exact destination. No animated marker covers card controls, and reduced-motion mode retains the static signal state.
- Pause buffers up to 500 events; Replay signals up to the latest 80 events for the selected route.
- Initial retained history updates counters and the feed, but only events from the latest three seconds signal; Replay is the explicit historical signal path.
- Every source and asset in this directory stays below 400 physical lines.

## Operational receipt

- Reviewed: 2026-08-31
- UI interaction review: Apple HIG Drag and Drop and Context Menus. Drag remains direct and forgiving, while always-visible controls and the stage menu provide discoverable non-drag alternatives.
- Official Apple references: <https://developer.apple.com/design/human-interface-guidelines/drag-and-drop>, <https://developer.apple.com/design/human-interface-guidelines/context-menus>
- Switch and progressive disclosure review: Apple HIG Toggles, W3C APG Switch Pattern, GOV.UK Details, and WCAG 2.1 Status Messages. The route mode toggle saves immediately, native `details` exposes suggestions on demand, and save/toast status uses existing polite status regions.
- Browser API package version: not applicable; Pointer Events and EventSource are browser platform APIs. Behavior tests ran on Node `v26.0.0`.
- Official Fetch reference: <https://fetch.spec.whatwg.org/#fetch-method>
- Official HTML form-control reference: <https://html.spec.whatwg.org/multipage/form-control-infrastructure.html>
- Official dialog reference: <https://html.spec.whatwg.org/dev/interactive-elements.html>, reviewed 2026-09-03. `showModal()` places the dialog at the top of the modal stack and `close()` performs the close operation.
- Official structured clone reference: <https://html.spec.whatwg.org/multipage/structured-data.html>, reviewed 2026-09-03. `structuredClone()` uses the platform structured clone operation for isolated draft values.
- Official Pointer Events reference: <https://www.w3.org/TR/pointerevents/>
- Official EventSource reference: <https://html.spec.whatwg.org/multipage/server-sent-events.html>
- Official CSP reference: <https://www.w3.org/TR/CSP3/>
- Official container query reference: <https://www.w3.org/TR/css-contain-3/#container-queries> — a candidate card declares `container-type: inline-size` and its contents query that container, so the layout follows the width the tier actually granted it.
- Search provider receipt: `/tmp/mantice-pointer-events-official.json`
- Provider search ID: `search_b8c90b0c70b94ac5a1e7cfa409d36980`
- EventSource provider receipt: `/tmp/mantice-eventsource-official.json`
- EventSource search ID: `search_026afe7b3c1546868022d193451df94e`
- Raw official result metadata:

```json
{
  "url": "https://www.w3.org/TR/pointerevents/",
  "title": "Pointer Events - W3C",
  "publish_date": "2026-07-01",
  "finding": "Element exposes setPointerCapture, releasePointerCapture, and hasPointerCapture; capture keeps subsequent pointer events targeted at the capture element until release."
}
```

```json
{
  "url": "https://html.spec.whatwg.org/multipage/server-sent-events.html",
  "title": "9.2 Server-sent events - HTML Standard",
  "raw_finding": "Last-Event-ID reports the EventSource object's last event ID string when the user agent reestablishes the connection."
}
```

```json
{
  "url": "https://www.w3.org/TR/CSP3/",
  "title": "Content Security Policy Level 3",
  "reviewed": "2026-07-20",
  "raw_finding": "style-src-attr overrides style-src for style attributes; a source-list mismatch is blocked."
}
```

The implementation sets capture only during an active primary-button pointer, releases it on `pointerup`, and cancels cleanly on `pointercancel`. Keyboard and button alternatives remain available without drag.

The Fetch and HTML living standards were reviewed on 2026-07-21 before the autosave change. Raw reviewed behavior: a fetch request carries its configured method/body, and mutable form controls expose their committed value to the change handler. Mantice sends one JSON full-registry `POST` per drained queue state and reads numeric input values only from committed `change` events.

The CSP Level 3 review confirmed that a `style` attribute falls back to `style-src` and is blocked when the source list does not allow inline style. Mantice therefore limits the exception to `style-src-attr`; external stylesheet loading remains restricted to same-origin, and inline scripts remain disallowed.
