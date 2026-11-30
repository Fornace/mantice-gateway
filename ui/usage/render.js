/* Usage page renderers. Each takes already-fetched payloads and writes one
   region. Panels are only rewritten when their markup actually changes, so a
   20s poll does not wipe selection or hover while someone is reading. */
import { byId } from '../routing/dom.js';
import {
  escapeHtml, number, usd, compactTokens, until, clockAt,
  actionTone, ACTION_LABEL, RANGE_NAMES,
} from './format.js';

const setText = (id, value) => { const node = byId(id); if (node) node.textContent = value; };

function setHtml(id, html) {
  const node = byId(id);
  if (!node || node.dataset.signature === html) return;
  node.innerHTML = html;
  node.dataset.signature = html;
}

/* Circuits are removed from the map once a route recovers, so anything the
   endpoint still reports is refusing traffic — including probe_ready, which
   has served its quarantine and is only waiting for the next probe. */
const blockedCircuits = circuits => circuits?.data || [];

/* One account usually trips on several models at once with the same provider
   message, so the raw circuit list repeats itself. Group per account: the
   account is what you top up or wait on, the models are detail. */
export function blockedAccounts(circuits) {
  const accounts = new Map();
  for (const circuit of blockedCircuits(circuits)) {
    const diagnosis = circuit.diagnosis || {};
    const id = circuit.provider_id || 'unknown account';
    const entry = accounts.get(id) || {
      id, models: [], routes: new Set(), failures: 0, resetAt: null,
      actions: new Set(), messages: new Map(), probing: false,
      probeReady: false, approximate: false,
      httpStatus: circuit.http_status, scope: diagnosis.scope || '',
    };
    const resetAt = diagnosis.reset_at || circuit.recovery_at;
    if (circuit.upstream_model) entry.models.push(circuit.upstream_model);
    for (const route of circuit.affected_routes || []) entry.routes.add(route);
    entry.failures += Number(circuit.failure_count || 0);
    entry.actions.add(diagnosis.action || 'investigate');
    /* Keep when each message was recorded: the provider's own wording often
       carries a relative phrase ("resets in 15h47m") that was true when the
       circuit opened and reads as a contradiction next to a live countdown. */
    const message = diagnosis.summary || diagnosis.provider_message || circuit.reason;
    if (message) entry.messages.set(message, circuit.updated_at || null);
    if (circuit.probe_inflight) entry.probing = true;
    if (circuit.state === 'probe_ready') entry.probeReady = true;
    /* A reset parsed from a bare local-time string has no timezone, so it can
       be hours out. Say so rather than presenting it as exact. */
    if (resetAt && diagnosis.reset_exact === false) entry.approximate = true;
    /* Latest reset wins: the account is usable once every model is back. */
    if (resetAt) entry.resetAt = Math.max(entry.resetAt || 0, resetAt);
    accounts.set(id, entry);
  }
  return [...accounts.values()].sort((a, b) =>
    (a.resetAt || Infinity) - (b.resetAt || Infinity));
}

const countModels = accounts =>
  accounts.reduce((sum, account) => sum + account.models.length, 0);

/* Red whenever any of an account's failures needs a human. */
const accountTone = account =>
  ([...account.actions].some(action => actionTone(action) === 'bad') ? 'bad' : 'warn');

/* ── Headline metrics ────────────────────────────────────── */
export function renderMetrics({ range, rangeKey, allTimeCost, blocked }) {
  const models = countModels(blocked);
  /* blockedAccounts sorts by reset ascending, so the first is the soonest. */
  const soonest = blocked.find(account => account.resetAt)?.resetAt;

  setText('usageSpend', usd(range.cost_usd));
  setText('usageSpendNote', `${usd(allTimeCost)} recorded all time`);

  setText('usageBlocked', String(blocked.length));
  const node = byId('usageBlocked');
  if (node) node.className = `metric-value ${blocked.length ? 'bad' : 'ok'}`;
  setText('usageBlockedNote', blocked.length
    ? `${models} model${models === 1 ? '' : 's'} down · next back ${until(soonest) || 'unknown'}`
    : 'every account accepting traffic');

  const input = Number(range.input_tokens || 0);
  const output = Number(range.output_tokens || 0);
  setText('usageTokens', compactTokens(input + output));
  setText('usageTokensNote', `${compactTokens(input)} in · ${compactTokens(output)} out`);

  setText('usageRequests', number(range.recorded_requests));
  setText('usageRequestsNote', `${number(range.successes)} ok · ${number(range.failures)} failed`);

  const window = range.range || {};
  const span = window.from == null
    ? 'All recorded history'
    : `${clockAt(window.from)} – ${clockAt((window.to_exclusive || 0) - 1)}`;
  setText('usageMeta', `${span} · ${RANGE_NAMES[rangeKey]} · refreshed ${clockAt(Date.now() / 1000)}`);
}

/* ── Blocked accounts ────────────────────────────────────── */
export function renderBlocked(accounts) {
  const badge = byId('blockedTabBadge');
  if (badge) {
    badge.textContent = accounts.length;
    badge.hidden = accounts.length === 0;
  }
  setText('usageBlockedSummary', accounts.length
    ? `${accounts.length} accounts · ${countModels(accounts)} models`
    : 'all clear');
  if (!accounts.length) {
    setHtml('usageBlockedList', '<div class="empty">No account is refusing traffic.</div>');
    return;
  }

  const body = accounts.map(account => {
    const tone = accountTone(account);
    const countdown = until(account.resetAt);
    const label = [...account.actions].map(action => ACTION_LABEL[action] || action).join(' + ');
    const approx = account.approximate ? '≈ ' : '';
    const when = countdown
      ? `${approx}back in ${escapeHtml(countdown)} · ${escapeHtml(clockAt(account.resetAt))}`
      : account.probeReady ? 'probe due' : 'no reset time given';
    const status = account.httpStatus ? `HTTP ${account.httpStatus}` : 'transport failure';
    const detail = [
      status,
      account.scope,
      account.probing ? 'probe in flight' : '',
      `${account.models.length} model${account.models.length === 1 ? '' : 's'}`,
      `${number(account.failures)} failures`,
    ].filter(Boolean).join(' · ');

    const message = [...account.messages][0];
    const routes = [...account.routes].map(route =>
      `<a class="route-chip" href="/routing?route=${encodeURIComponent(route)}">${escapeHtml(route)}</a>`).join('');
    return `<tr class="is-${tone}">
      <td class="usage-primary">${escapeHtml(account.id)}<small>${escapeHtml(account.models.join(', ') || '—')}</small>
        ${message ? `<small>${escapeHtml(message[0])}${message[1] ? ` · ${escapeHtml(clockAt(message[1]))}` : ''}</small>` : ''}
      </td>
      <td><span class="usage-state ${tone}">${escapeHtml(label)}</span><small>${escapeHtml(detail)}</small></td>
      <td class="usage-when${countdown ? '' : ' unknown'}">${when}${account.approximate ? '<small>approximate</small>' : ''}</td>
      <td><div class="usage-routes">${routes || '—'}</div></td>
    </tr>`;
  }).join('');
  setHtml('usageBlockedList', `<div class="usage-table-scroll"><table class="usage-table"><thead><tr>
    <th>Account</th><th>Status</th><th>Return</th><th>Routes</th>
  </tr></thead><tbody>${body}</tbody></table></div>`);
}
