/* Interactive, bounded tables for upstream burn, models, and issued API tokens. */
import { byId } from '../routing/dom.js';
import { escapeHtml, number, usd, compactTokens, until, clockAt, windowLabel } from './format.js';
import { filterModels, filterTokens, pageRows, sortRows } from './table.js';

const DEFAULTS = {
  burn: { key: 'cost', direction: 'desc', page: 1 },
  models: { key: 'cost', direction: 'desc', page: 1, query: '' },
  tokens: { key: 'spend', direction: 'desc', page: 1, query: '' },
};

let state;
let latestProviders = {};
let latestDeploymentStats = {};
let latestTokens = [];

const setText = (id, text) => { const node = byId(id); if (node) node.textContent = text; };
const setHtml = (id, html) => {
  const node = byId(id);
  if (!node || node.dataset.signature === html) return;
  node.innerHTML = html;
  node.dataset.signature = html;
};

export function resetUsageTables() {
  state = structuredClone(DEFAULTS);
  latestProviders = {};
  latestDeploymentStats = {};
  latestTokens = [];
}

resetUsageTables();

function sortHead(table, key, label, align = '') {
  const selected = state[table].key === key;
  const direction = selected ? state[table].direction : 'none';
  const arrow = selected ? (direction === 'asc' ? '↑' : '↓') : '';
  return `<th class="${align}" aria-sort="${direction === 'none' ? 'none' : `${direction}ending`}">
    <button type="button" data-usage-table="${table}" data-usage-sort="${key}">${label}<span>${arrow}</span></button>
  </th>`;
}

function pager(table, result) {
  if (result.pages <= 1) return '';
  return `<nav class="usage-pager" aria-label="${table} pages">
    <button type="button" data-usage-table="${table}" data-usage-page="${result.page - 1}"
      ${result.page === 1 ? 'disabled' : ''} aria-label="Previous page">←</button>
    <span>${result.page} / ${result.pages}</span>
    <button type="button" data-usage-table="${table}" data-usage-page="${result.page + 1}"
      ${result.page === result.pages ? 'disabled' : ''} aria-label="Next page">→</button>
  </nav>`;
}

function tableShell(head, body, empty, pagerHtml = '') {
  const content = body || `<tr><td class="usage-table-empty" colspan="8">${empty}</td></tr>`;
  return `<div class="usage-table-scroll"><table class="usage-table"><thead><tr>${head}</tr></thead>
    <tbody>${content}</tbody></table></div>${pagerHtml}`;
}

function burnRows(providers) {
  return Object.entries(providers || {}).map(([account, stat]) => ({
    account,
    cost: Number(stat.cost_usd || 0),
    requests: Number(stat.requests || 0),
    tokens: Number(stat.input_tokens || 0) + Number(stat.output_tokens || 0),
  }));
}

export function renderBurn(providers) {
  latestProviders = providers || {};
  const rows = burnRows(latestProviders);
  const total = rows.reduce((sum, row) => sum + row.cost, 0);
  const sorted = sortRows(rows, state.burn.key, state.burn.direction);
  const result = pageRows(sorted, state.burn.page);
  state.burn.page = result.page;
  setText('usageBurnSummary', rows.length ? `${rows.length} · ${usd(total)}` : 'No traffic');

  const head = [
    sortHead('burn', 'account', 'Account'), sortHead('burn', 'cost', 'Spend', 'num'),
    sortHead('burn', 'tokens', 'Tokens', 'num'), sortHead('burn', 'requests', 'Requests', 'num'),
  ].join('');
  const body = result.rows.map(row => `<tr>
    <td class="usage-primary">${escapeHtml(row.account)}</td>
    <td class="num"><strong>${escapeHtml(usd(row.cost))}</strong><small>${total ? `${Math.round(row.cost / total * 100)}%` : '—'}</small></td>
    <td class="num">${compactTokens(row.tokens)}</td><td class="num">${number(row.requests)}</td>
  </tr>`).join('');
  setHtml('usageBurnList', tableShell(head, body, 'No traffic in this window.', pager('burn', result)));
}

function modelRows(deploymentStats) {
  return Object.entries(deploymentStats || {}).map(([id, stat]) => {
    const cost = Number(stat.cost_usd || 0);
    const requests = Number(stat.requests || 0);
    const successes = Number(stat.successes || 0);
    const inTokens = Number(stat.input_tokens || 0);
    const cachedTokens = Number(stat.cached_input_tokens || 0);
    const outTokens = Number(stat.output_tokens || 0);
    const latency = Number(stat.average_latency_ms || 0);
    const successRate = requests ? Math.round((successes / requests) * 100) : 100;
    return {
      id,
      model: stat.model || id,
      provider_id: stat.provider_id || '—',
      cost,
      requests,
      successes,
      successRate,
      inTokens,
      cachedTokens,
      outTokens,
      tokens: inTokens + outTokens,
      latency,
    };
  });
}

export function renderModels(deploymentStats) {
  latestDeploymentStats = deploymentStats || {};
  const all = modelRows(latestDeploymentStats);
  const total = all.reduce((sum, row) => sum + row.cost, 0);
  const filtered = filterModels(all, state.models.query);
  const sorted = sortRows(filtered, state.models.key, state.models.direction);
  const result = pageRows(sorted, state.models.page);
  state.models.page = result.page;
  setText('usageModelSummary', all.length ? `${filtered.length} / ${all.length} · ${usd(total)}` : 'No models');

  const head = [
    sortHead('models', 'model', 'Model'),
    sortHead('models', 'provider_id', 'Provider'),
    sortHead('models', 'cost', 'Spend', 'num'),
    sortHead('models', 'tokens', 'Tokens', 'num'),
    sortHead('models', 'requests', 'Requests', 'num'),
    sortHead('models', 'latency', 'Latency', 'num'),
    sortHead('models', 'successRate', 'Success', 'num'),
  ].join('');

  const body = result.rows.map(row => {
    const cacheNote = row.cachedTokens
      ? `${compactTokens(row.cachedTokens)} cached`
      : `${compactTokens(row.inTokens)} in · ${compactTokens(row.outTokens)} out`;
    const rateClass = row.successRate < 95 ? 'bad' : row.successRate < 99 ? 'warn' : 'ok';
    return `<tr>
      <td class="usage-primary">${escapeHtml(row.model)}<small>${escapeHtml(row.id)}</small></td>
      <td>${escapeHtml(row.provider_id)}</td>
      <td class="num"><strong>${escapeHtml(usd(row.cost))}</strong><small>${total ? `${Math.round(row.cost / total * 100)}%` : '—'}</small></td>
      <td class="num"><strong>${compactTokens(row.tokens)}</strong><small>${cacheNote}</small></td>
      <td class="num">${number(row.requests)}</td>
      <td class="num">${row.latency}ms</td>
      <td class="num"><span class="usage-state ${rateClass}">${row.successRate}%</span></td>
    </tr>`;
  }).join('');
  setHtml('usageModelList', tableShell(head, body, 'No model traffic in this window.', pager('models', result)));
}

function tokenRows(payload) {
  if (!Array.isArray(payload)) throw new Error('Per-key usage is unavailable');
  return payload.map(row => {
    const token = row.token;
    const usage = row.usage;
    const budget = Number(token?.max_budget_usd || 0);
    const budgetSpend = Number(token?.spend_usd || 0);
    const now = Date.now() / 1000;
    const quotaCurrent = token && now < Number(token.window_start) + Number(token.window_seconds);
    const budgetCurrent = token && (!token.budget_window_seconds || (token.budget_reset_at && now < token.budget_reset_at));
    const ratios = token ? [
      token.request_limit && quotaCurrent ? token.requests_used / token.request_limit : 0,
      token.token_limit && quotaCurrent ? token.tokens_used / token.token_limit : 0,
      budget && budgetCurrent ? budgetSpend / budget : 0,
    ] : [];
    const ratio = Math.max(0, ...ratios);
    const status = !token ? (row.kind === 'unattributed' ? 'Unattributed' : 'Unknown')
      : token.deleted ? 'Retired' : !token.enabled || (token.expires_at && now >= token.expires_at) ? 'Disabled'
        : ratio >= 1 ? 'At limit' : ratio >= 0.8 ? 'Near limit' : 'Active';
    return {
      ...token, fingerprint: row.fingerprint,
      label: token?.label || (row.kind === 'unattributed' ? 'Unattributed' : 'Unknown key'),
      spend: Number(usage.cost_usd), budget, budgetSpend,
      tokens: Number(usage.input_tokens) + Number(usage.output_tokens), requests: Number(usage.requests),
      status, statusRank: { Disabled: 4, 'At limit': 3, 'Near limit': 2, Retired: 1, Active: 0, Unknown: 0, Unattributed: 0 }[status],
    };
  });
}

export function renderTokens(payload) {
  const all = tokenRows(payload);
  latestTokens = payload;
  const total = all.reduce((sum, token) => sum + token.spend, 0);
  const filtered = filterTokens(all, state.tokens.query);
  const sorted = sortRows(filtered, state.tokens.key, state.tokens.direction);
  const result = pageRows(sorted, state.tokens.page);
  state.tokens.page = result.page;
  setText('usageTokenSummary', `${filtered.length} / ${all.length} · ${usd(total)}`);

  const head = [
    sortHead('tokens', 'label', 'Token'), sortHead('tokens', 'user_id', 'Owner'),
    sortHead('tokens', 'spend', 'Spend', 'num'), sortHead('tokens', 'tokens', 'Tokens', 'num'),
    sortHead('tokens', 'requests', 'Requests', 'num'), sortHead('tokens', 'statusRank', 'Quota and budget'),
  ].join('');
  const body = result.rows.map(token => {
    const quota = token.window_seconds
      ? `Quota counter: ${compactTokens(token.tokens_used)}${token.token_limit ? ` / ${compactTokens(token.token_limit)}` : ''} tokens · ${number(token.requests_used)}${token.request_limit ? ` / ${number(token.request_limit)}` : ''} requests · ${windowLabel(token.window_seconds)} since ${clockAt(token.window_start)}` : '';
    const budget = token.budget || token.budgetSpend || token.budget_window_seconds
      ? `Budget counter: ${usd(token.budgetSpend)}${token.budget ? ` / ${usd(token.budget)}` : ''} · ${token.budget_window_seconds ? windowLabel(token.budget_window_seconds) : 'no reset'}${token.budget_reset_at ? ` · ${Number(token.budget_reset_at) <= Date.now() / 1000 ? 'reset due' : `resets in ${until(token.budget_reset_at)}`}` : ''}` : '';
    return `<tr>
      <td class="usage-primary">${escapeHtml(token.label)}<small>${escapeHtml(token.fingerprint || '—')}</small></td>
      <td>${escapeHtml(token.user_id || '—')}</td>
      <td class="num"><strong>${escapeHtml(usd(token.spend))}</strong></td>
      <td class="num">${compactTokens(token.tokens)}</td><td class="num">${number(token.requests)}</td>
      <td><span class="usage-state ${token.status.toLowerCase().replace(' ', '-')}">${escapeHtml(token.status)}</span>${quota ? `<small>${escapeHtml(quota)}</small>` : ''}${budget ? `<small>${escapeHtml(budget)}</small>` : ''}</td>
    </tr>`;
  }).join('');
  setHtml('usageTokenList', tableShell(head, body, 'No matching tokens.', pager('tokens', result)));
}

export function handleUsageClick(event) {
  const control = event.target.closest('[data-usage-table]');
  if (!control) return false;
  const table = control.dataset.usageTable;
  if (!state[table]) return false;
  if (control.dataset.usageSort) {
    const key = control.dataset.usageSort;
    const current = state[table];
    if (current.key === key) current.direction = current.direction === 'desc' ? 'asc' : 'desc';
    else current.direction = ['account', 'label', 'user_id', 'model', 'provider_id'].includes(key) ? 'asc' : 'desc';
    current.key = key;
    current.page = 1;
  } else if (control.dataset.usagePage) {
    state[table].page = Number(control.dataset.usagePage);
  }
  if (table === 'burn') renderBurn(latestProviders);
  else if (table === 'models') renderModels(latestDeploymentStats);
  else renderTokens(latestTokens);
  return true;
}

export function handleUsageInput(event) {
  if (event.target.id === 'usageTokenSearch') {
    state.tokens.query = event.target.value;
    state.tokens.page = 1;
    renderTokens(latestTokens);
    return true;
  }
  if (event.target.id === 'usageModelSearch') {
    state.models.query = event.target.value;
    state.models.page = 1;
    renderModels(latestDeploymentStats);
    return true;
  }
  return false;
}
