# Admin resource lifecycle

Reviewed: 2026-09-03

Mantice separates operator-managed resources from immutable observations. The
Users screen is the management surface for identities, access groups, token
policy, quota windows, and monetary budgets. Statistics and circuit history are
observation surfaces.

## Lifecycle matrix

| Resource | Create | Read | Edit | Terminal action |
| --- | --- | --- | --- | --- |
| User | Add user | User card and usage | Name, plan, access group | Delete access and retire tokens |
| Access group | Add access group | Policy, spend, members | Name, description, allowlist, limits, window | Delete only when empty |
| API token | Issue token | Sanitized policy and counters | Label, allowlist, limits, windows, expiry, enabled | Revoke or delete access |
| Quota counters | Admission | Current counters | Explicit reset transition | Retained with retired token metadata |
| Usage events | Gateway | Aggregated by time range | Immutable | Retention policy only |
| Circuit events | Gateway | Recent attributed failures | Immutable | Retention policy only |

A plan is currently an informational user label. It is editable with the user
and has no independent lifecycle.

## Users

`POST /admin/users` creates an immutable user ID. `PATCH
/admin/users/:id` edits only supplied fields. `group_id: null` clears an access
group assignment. `DELETE /admin/users/:id` disables every active token and
retires the identity in one transaction.

Deletion removes the user from active management views and authentication. It
preserves the user row, token rows, token issuance receipts, usage events, and
route failure events for attribution and idempotency.

## Access groups

Access groups are separate from routing model groups.

- `GET /admin/groups`
- `POST /admin/groups`
- `GET /admin/groups/:id`
- `PATCH /admin/groups/:id`
- `DELETE /admin/groups/:id`

Group deletion returns conflict while an active user is assigned. A group model
allowlist intersects with each token allowlist. A missing assigned group denies
access instead of widening it.

Changing `budget_window_seconds` starts a new accounting window. Sending
`reset_window: true` clears group spend and request counters while retaining the
window duration. Group request counters are reserved at admission inside the
same immediate transaction as token admission. Completion charges group spend
without incrementing requests a second time.

## API tokens

`POST /admin/tokens` requires an `Idempotency-Key`. The plaintext bearer secret
appears only in the first successful response. Lists, reports, edits, and later
idempotency responses expose only a 12-character fingerprint.

`PATCH /admin/tokens/:fingerprint` accepts these mutable fields:

- `label`
- `allowed_models`
- `request_limit`
- `token_limit`
- `window_seconds`
- `max_budget_usd`
- `budget_window_seconds`
- `expires_at`
- `enabled`
- `reset_quota_window`
- `reset_budget_window`

Changing `window_seconds` clears request and token counters and starts a new
quota window. Changing `budget_window_seconds` clears spend and starts a new
budget window. Explicit reset flags perform the same transition without
changing duration. Limit-only edits preserve counters.

`enabled: false` is reversible revocation. `DELETE
/admin/tokens/:fingerprint` is terminal removal from active management and
authentication. Both preserve issuance receipts and historical attribution.
Reusing an issuance key after deletion cannot create another secret.

## Error and privacy behavior

Identity and token responses use `Cache-Control: no-store, private` and
`Pragma: no-cache`. Invalid supplied fields fail with `400`; duplicate IDs and
assigned-group deletion fail with `409`; missing resources fail with `404`.
Control-plane writes remain unavailable during deploy handoff.

User and access-group IDs are immutable. Renaming means editing the display
name. Token fingerprints and bearer secrets are immutable.

## Monetary budget boundary

Request limits are strict admission counters. Monetary spend is known after a
provider response. Concurrent requests can therefore exceed a configured money
cap. The UI calls these budgets and displays current spend, cap, and reset time;
it does not represent them as prepaid reservations.

## Verification

The lifecycle is covered by Rust tests for creation, partial updates, strict
validation, group deletion conflicts, token issuance idempotency, soft deletion,
retired attribution, quota resets, group request reservation, and post-response
spend. Users UI tests cover form normalization and policy rendering. Local
browser verification covers add, edit, issue, enable or disable, deletion
conflict, cascade retirement, empty-group deletion, and mobile overflow.
