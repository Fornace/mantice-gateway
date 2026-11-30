import { changeSort, filterRows, pageRows, pagerHtml, sortRows } from '../shared/data-table.js';

let deps = null;
const busy = new Set();
const tableState = { key: 'model', direction: 'asc', page: 1, query: '' };

export function adapterPresentation(row) {
  if (row.actionable === false) return { className: 'off', label: 'unavailable', action: null };
  if (row.status === 'ready') return { className: 'ok', label: 'ready', action: 'Retest and rebuild' };
  if (row.status === 'invalid') return { className: 'bad', label: 'invalid', action: 'Retest and rebuild' };
  return { className: 'off', label: 'missing', action: 'Build' };
}

export function adapterDetail(row) {
  if (row.actionable === false) return row.actionability_reason || 'no enabled deployment';
  if (row.status === 'missing') return 'pass-through';
  const capabilities = row.adapter?.capabilities;
  if (!capabilities) return row.adapter?.reason || 'verified contract';
  const limits = [];
  if (capabilities.buffered === false) limits.push('streaming only');
  if (capabilities.streaming === false) limits.push('buffered only');
  if (capabilities.tools === false) limits.push('no tools');
  const contract = row.adapter?.reason || 'verified contract';
  return limits.length ? `${limits.join(' · ')}: ${contract}` : contract;
}

function generatedAt(row) {
  const timestamp = Number(row.adapter?.generated?.at || 0);
  return timestamp ? new Date(timestamp * 1000).toLocaleString() : 'Not tested';
}

function key(provider, model) { return `${provider}\n${model}`; }

function notice(message, actions = []) {
  const node = document.getElementById('modelAdaptersNotice');
  if (!node) return;
  if (!message) { node.hidden = true; node.innerHTML = ''; return; }
  node.hidden = false;
  node.innerHTML = `<span>${deps.escapeHtml(message)}</span>${actions.map(action => `<button data-adapter-quick="${deps.escapeHtml(action.id)}">${deps.escapeHtml(action.label)}</button>`).join('')}`;
}

function quickAction(id) {
  if (id === 'add_provider') document.getElementById('addProviderButton')?.click();
  if (id === 'discover_models') document.getElementById('providersDiscoverButton')?.click();
}

export async function waitForAdapterRun(statusUrl, api, pollMs = 1500, maxAttempts = 240) {
  for (let attempt = 0; attempt < maxAttempts; attempt += 1) {
    const run = await api(statusUrl);
    if (run.status === 'succeeded') return run.result;
    if (run.status === 'failed') {
      const error = new Error(run.error || run.result?.error?.message || 'Adapter generation failed.');
      error.details = run.result;
      throw error;
    }
    if (!['queued', 'executing'].includes(run.status)) {
      throw new Error(`Adapter run returned unexpected status: ${run.status || 'missing'}.`);
    }
    await new Promise(resolve => setTimeout(resolve, pollMs));
  }
  throw new Error('Adapter run is still active after the polling limit. Check its run URL for status.');
}

async function rewrite(button) {
  const provider = button.dataset.adapterProvider;
  const model = button.dataset.adapterModel;
  const id = key(provider, model);
  if (busy.has(id)) return;
  busy.add(id); notice('Running the structured-content probe and Flash adapter compiler…'); render();
  try {
    const run = await deps.api('/admin/model-adapters/rewrite', {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ provider_id: provider, model }),
    });
    notice(`Adapter run ${run.id} is ${run.status}; it continues safely if this page closes.`);
    await waitForAdapterRun(run.status_url, deps.api);
    deps.toast(`Adapter verified for ${model}.`);
    notice('');
    await deps.refresh(false);
  } catch (error) {
    notice(error.message, error.details?.quick_actions || []);
    deps.toast(error.message);
  } finally {
    busy.delete(id); render();
  }
}

export function render() {
  if (!deps) return;
  const target = document.getElementById('modelAdapters');
  const summary = document.getElementById('adapterSummary');
  if (!target || !summary) return;
  const rows = (deps.app.adapters || []).filter(row => row.deployed).map(row => ({
    ...row, providerLabel: row.provider_name || row.provider_id,
    statusRank: { invalid: 2, missing: 1, ready: 0 }[row.status] || 0,
    generatedAt: Number(row.adapter?.generated?.at || 0),
  }));
  const ready = rows.filter(row => row.status === 'ready').length;
  const filtered = filterRows(rows, tableState.query, ['model', 'providerLabel', 'provider_id', 'status']);
  const result = pageRows(sortRows(filtered, tableState.key, tableState.direction), tableState.page);
  tableState.page = result.page;
  summary.textContent = `${filtered.length}/${rows.length} · ${ready} ready`;
  target.innerHTML = result.rows.length ? result.rows.map(row => {
    const presentation = adapterPresentation(row);
    const running = busy.has(key(row.provider_id, row.model));
    return `<tr>
      <td><strong>${deps.escapeHtml(row.model)}</strong><br><span>${(row.deployments || []).length} deployment${(row.deployments || []).length === 1 ? '' : 's'}</span></td>
      <td>${deps.escapeHtml(row.provider_name || row.provider_id)}<br><span>${deps.escapeHtml(row.provider_id)}</span></td>
      <td><span class="status ${presentation.className}"><span class="dot ${presentation.className === 'ok' ? 'live' : presentation.className === 'bad' ? 'bad' : ''}"></span>${presentation.label}</span><br><span>${deps.escapeHtml(adapterDetail(row))}</span></td>
      <td>${deps.escapeHtml(generatedAt(row))}</td>
      <td class="row-actions">${presentation.action ? `<button type="button" class="ghost adapter-action" data-adapter-provider="${deps.escapeHtml(row.provider_id)}" data-adapter-model="${deps.escapeHtml(row.model)}" ${running ? 'disabled aria-busy="true"' : ''}>${running ? 'Testing…' : presentation.action}</button>` : ''} <button type="button" class="ghost action-reset" data-reset-provider="${deps.escapeHtml(row.provider_id)}" title="Reset quota / clear circuit">Reset</button></td>
    </tr>`;
  }).join('') : '<tr><td colspan="5" class="empty">Deploy a provider model to manage its adapter.</td></tr>';
  document.getElementById('adapterPager').innerHTML = pagerHtml('adapters', result);
  document.querySelectorAll('[data-adapter-sort]').forEach(control => {
    const selected = control.dataset.adapterSort === tableState.key;
    control.parentElement.setAttribute('aria-sort', selected ? `${tableState.direction}ending` : 'none');
    control.querySelector('span').textContent = selected ? (tableState.direction === 'asc' ? '↑' : '↓') : '';
  });
}

export function mountAdapters(options) {
  deps = options;
  const table = document.getElementById('adapterPanel');
  const noticeNode = document.getElementById('modelAdaptersNotice');
  const search = document.getElementById('adapterSearch');
  const click = event => {
    const resetButton = event.target.closest('[data-reset-provider]');
    if (resetButton) {
      const providerId = resetButton.dataset.resetProvider;
      deps.api(`/admin/providers/${encodeURIComponent(providerId)}/reset-quota`, { method: 'POST' })
        .then(res => deps.toast(res.message || 'Reset complete.'))
        .catch(err => deps.toast(`Reset failed: ${err.message}`));
      return;
    }
    const adapterButton = event.target.closest('[data-adapter-provider]');
    const quick = event.target.closest('[data-adapter-quick]');
    const sort = event.target.closest('[data-adapter-sort]');
    const page = event.target.closest('[data-table="adapters"]');
    if (adapterButton) rewrite(adapterButton);
    if (quick) quickAction(quick.dataset.adapterQuick);
    if (sort) { changeSort(tableState, sort.dataset.adapterSort, ['model', 'providerLabel']); render(); }
    if (page) { tableState.page = Number(page.dataset.page); render(); }
  };
  const input = event => { tableState.query = event.target.value; tableState.page = 1; render(); };
  table?.addEventListener('click', click);
  search?.addEventListener('input', input);
  noticeNode?.addEventListener('click', click);
  return {
    render,
    cleanup() {
      table?.removeEventListener('click', click);
      search?.removeEventListener('input', input);
      noticeNode?.removeEventListener('click', click);
      deps = null;
      busy.clear();
    },
  };
}
