import { changeSort, filterRows, pageRows, pagerHtml, sortRows } from '../shared/data-table.js';

async function api(path) {
  const response = await fetch(path, { credentials: 'same-origin' });
  if (!response.ok) throw new Error(`${response.status} ${response.statusText || 'request failed'}`);
  return response.json();
}

const number = value => Number(value || 0).toLocaleString(undefined, { maximumFractionDigits: 1 });
const money = value => `$${Number(value || 0).toLocaleString(undefined, { maximumFractionDigits: 4 })}`;
const compactTokens = value => {
  const n = Number(value || 0);
  if (!n) return 'unknown';
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(n % 1_000_000 ? 1 : 0)}M`;
  return `${Math.round(n / 1_000)}k`;
};

function reasoning(card) {
  const configured = card.configured_reasoning || {};
  if (configured.enabled === false) return 'Off';
  if (configured.enabled === true) return configured.effort ? `On · ${configured.effort}` : 'On';
  const native = card.card?.reasoning || {};
  return native.default_enabled ? `Native · ${native.default_effort || 'on'}` : native.mode || 'Unknown';
}

function modelRows(cards, routing, stats) {
  const deployments = new Map((routing.deployments || []).map(row => [row.id, row]));
  return (cards.data || []).map(card => {
    const deployment = deployments.get(card.deployment_id) || {};
    const observed = stats.deployment_stats?.[card.deployment_id] || {};
    return {
      ...card, deployment, observed,
      requests: Number(observed.requests || 0),
      latency: Number(observed.average_latency_ms || 0),
      throughput: Number(observed.output_tokens_per_second || 0),
      successRate: observed.requests ? Number(observed.successes || 0) / observed.requests : 0,
    };
  }).sort((a, b) => b.requests - a.requests || a.model_group.localeCompare(b.model_group));
}

function rowHtml(row) {
  const limits = row.card?.limits || {};
  const plan = Number(row.deployment.input_cost_per_token || 0) === 0
    && Number(row.deployment.output_cost_per_token || 0) === 0;
  const cost = plan ? 'Plan' : `${money(row.deployment.input_cost_per_token * 1e6)} / ${money(row.deployment.output_cost_per_token * 1e6)}`;
  const costNote = plan ? 'prepaid subscription' : 'per 1M input / output';
  return `<tr>
    <td><strong>${escapeHtml(row.model_group)}</strong><span class="model-sub">${escapeHtml(row.deployment.provider_id || row.provider_id)} · P${number(row.deployment.priority)}</span></td>
    <td><strong>${escapeHtml(row.upstream_model)}</strong><span class="model-sub">${escapeHtml(row.deployment_id)}</span></td>
    <td>${escapeHtml(reasoning(row))}</td>
    <td>${compactTokens(limits.max_input_tokens)} / ${compactTokens(limits.max_output_tokens)}</td>
    <td>${cost}<span class="model-sub">${costNote}</span></td>
    <td class="num">${row.requests ? number(row.requests) : '—'}<span class="model-sub">${row.requests ? `${number(row.latency)} ms` : 'no traffic'}</span></td>
    <td>${row.throughput ? `${number(row.throughput)} tok/s` : '—'}<span class="model-sub">${row.requests ? `${(row.successRate * 100).toFixed(1)}% success` : 'not measured'}</span></td>
  </tr>`;
}

function benchmarkHtml(rows) {
  const measured = rows.filter(row => row.requests && row.throughput);
  const fastest = [...measured].sort((a, b) => b.throughput - a.throughput)[0];
  const quickest = [...measured].sort((a, b) => a.latency - b.latency)[0];
  const busiest = rows[0];
  const tile = (label, row, value, note) => `<article class="model-benchmark"><span>${label}</span><strong>${value}</strong><small>${row ? escapeHtml(row.upstream_model) : 'Waiting for traffic'}</small><small>${note}</small></article>`;
  return [
    tile('Fastest output', fastest, fastest ? `${number(fastest.throughput)} tok/s` : '—', 'Observed completed output / total latency'),
    tile('Lowest latency', quickest, quickest ? `${number(quickest.latency)} ms` : '—', 'End-to-end gateway average'),
    tile('Most used', busiest, busiest?.requests ? number(busiest.requests) : '—', 'Requests in the selected window'),
  ].join('');
}

export function mountModelStats({ getRange }) {
  const button = document.querySelector('[data-stats-tab="models"]');
  const body = document.getElementById('modelStatsBody');
  const benchmarks = document.getElementById('modelBenchmarks');
  const summary = document.getElementById('modelStatsSummary');
  const search = document.getElementById('modelStatsSearch');
  const scope = document.getElementById('modelStatsScope');
  const pager = document.getElementById('modelStatsPager');
  const state = { key: 'requests', direction: 'desc', page: 1 };
  let allRows = [];
  let loadedRange = '';
  function render() {
    const scoped = allRows.filter(row => {
      if (scope.value === 'active' && !row.requests) return false;
      if (scope.value === 'public' && row.model_group.endsWith('/*')) return false;
      return true;
    });
    const filtered = filterRows(scoped, search.value, ['model_group', 'upstream_model', 'provider_id', 'deployment_id']);
    const result = pageRows(sortRows(filtered, state.key, state.direction), state.page);
    state.page = result.page;
    body.innerHTML = result.rows.map(rowHtml).join('') || '<tr><td class="empty" colspan="7">No matching models.</td></tr>';
    pager.innerHTML = pagerHtml('model-stats', result);
    summary.textContent = `${filtered.length} · ${allRows.filter(row => row.requests).length} active`;
    document.querySelectorAll('[data-model-sort]').forEach(control => {
      const selected = control.dataset.modelSort === state.key;
      control.parentElement.setAttribute('aria-sort', selected ? `${state.direction}ending` : 'none');
      control.querySelector('span').textContent = selected ? (state.direction === 'asc' ? '↑' : '↓') : '';
    });
  }
  async function load(force = false) {
    const range = getRange();
    if (!force && range === loadedRange) return;
    body.innerHTML = '<tr><td colspan="7">Loading model operating facts…</td></tr>';
    const [cards, routing, stats] = await Promise.all([
      api('/admin/model-cards'), api('/admin/routing'),
      api(`/admin/stats/range?range=${encodeURIComponent(range)}`),
    ]);
    allRows = modelRows(cards, routing, stats);
    render();
    benchmarks.innerHTML = benchmarkHtml(allRows);
    loadedRange = range;
  }
  const onSearchInput = () => { state.page = 1; render(); };
  const onScopeChange = () => { state.page = 1; render(); };
  const onTableClick = event => {
    const sort = event.target.closest('[data-model-sort]');
    const page = event.target.closest('[data-table="model-stats"]');
    if (sort) changeSort(state, sort.dataset.modelSort, ['model_group', 'upstream_model']);
    else if (page) state.page = Number(page.dataset.page);
    else return;
    render();
  };
  const onButtonClick = () => load().catch(error => { summary.textContent = error.message; });
  const onStatsRange = () => {
    if (button.getAttribute('aria-selected') === 'true') load(true).catch(() => {});
  };
  search.addEventListener('input', onSearchInput);
  scope.addEventListener('change', onScopeChange);
  document.addEventListener('click', onTableClick);
  button.addEventListener('click', onButtonClick);
  document.addEventListener('mantice:stats-range', onStatsRange);
  return () => {
    search.removeEventListener('input', onSearchInput);
    scope.removeEventListener('change', onScopeChange);
    button.removeEventListener('click', onButtonClick);
    document.removeEventListener('click', onTableClick);
    document.removeEventListener('mantice:stats-range', onStatsRange);
  };
}
