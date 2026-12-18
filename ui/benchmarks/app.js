import {
  MAX_POLL_ATTEMPTS, POLL_INTERVAL_MS, archiveAction, isTerminal, listUrl,
  rerunUrl, resultText, shouldPoll,
} from './model.js';
import { changeSort, filterRows, pageRows, pagerHtml, sortRows } from '../shared/data-table.js';
import { syncFilterSelect } from '../shared/filter-select.js';

const $ = id => document.getElementById(id);
const escapeHtml = value => String(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;');

let active = false;
let currentRun = null;
let pollTimer = null;
let pollAttempts = 0;
let latestRuns = [];
const runTable = { key: 'time', direction: 'desc', page: 1, query: '' };

async function api(path, options = {}) {
  const response = await fetch(path, { credentials: 'same-origin', ...options });
  if (response.status === 401) {
    location.assign(`/login?next=${encodeURIComponent(location.pathname)}`);
    throw new Error('Authentication required');
  }
  const body = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(body?.error?.message || `HTTP ${response.status}`);
  return body;
}

function date(value) { return new Date(Number(value || 0) * 1000).toLocaleString(); }
function suiteLabel(value) { return value === 'api-compatibility' ? 'API compatibility' : 'PACE'; }

async function loadModels() {
  const body = await api('/v1/models');
  const select = $('model');
  if (!select) return;
  select.innerHTML = (body.data || []).map(row => `<option value="${escapeHtml(row.id)}">${escapeHtml(row.id)}</option>`).join('');
  syncFilterSelect(select, { mono: true, placeholder: 'Filter models...', emptyText: 'No matching models' });
}

function rowActions(run) {
  const disabled = isTerminal(run) ? '' : ' disabled title="Available when the run finishes"';
  const lifecycle = archiveAction(run);
  return `<div class="run-row-actions"><button class="ghost" data-run-action="rerun" data-run-id="${escapeHtml(run.id)}" data-archived="${run.archived}"${disabled}>Again</button><button class="ghost" data-run-action="lifecycle" data-run-id="${escapeHtml(run.id)}" data-archived="${run.archived}"${disabled}>${lifecycle.label}</button></div>`;
}

function renderRuns() {
  const rows = latestRuns.map(run => ({ ...run, suiteName: suiteLabel(run.suite), time: Number(run.archived_at || run.created_at || 0) }));
  const filtered = filterRows(rows, runTable.query, ['suiteName', 'model', 'status', 'id']);
  const result = pageRows(sortRows(filtered, runTable.key, runTable.direction), runTable.page);
  runTable.page = result.page;
  $('runs').innerHTML = result.rows.length ? result.rows.map(run => `<tr class="${run.archived ? 'archived' : ''}"><td><a class="run-link" href="/benchmarks/${encodeURIComponent(run.id)}"><strong>${escapeHtml(run.suiteName)}</strong><small>${escapeHtml(run.id)}</small></a></td><td>${escapeHtml(run.model)}</td><td><span class="status ${escapeHtml(run.status)}">${escapeHtml(run.status)}</span></td><td>${escapeHtml(run.archived ? `Archived ${date(run.archived_at)}` : date(run.created_at))}</td><td>${rowActions(run)}</td></tr>`).join('') : '<tr><td class="empty" colspan="5">No matching runs.</td></tr>';
  $('runPager').innerHTML = pagerHtml('benchmark-runs', result);
  document.querySelectorAll('[data-run-sort]').forEach(control => {
    const selected = control.dataset.runSort === runTable.key;
    control.parentElement.setAttribute('aria-sort', selected ? `${runTable.direction}ending` : 'none');
    control.querySelector('span').textContent = selected ? (runTable.direction === 'asc' ? '↑' : '↓') : '';
  });
}

async function loadRuns() {
  const includeArchived = Boolean($('includeArchived')?.checked);
  latestRuns = (await api(listUrl(includeArchived))).data || [];
  renderRuns();
}

function openDialog(suite) {
  $('suite').value = suite || 'pace';
  $('promptField').hidden = $('suite').value !== 'pace';
  $('runDialog').showModal();
}

async function startRun(event) {
  event.preventDefault();
  const suite = $('suite').value;
  const body = { suite, model: $('model').value };
  if (suite === 'pace') body.prompt = $('prompt').value;
  if (suite === 'api-compatibility') {
    body.apis = ['chat', 'responses', 'anthropic', 'completions', 'embeddings', 'image', 'speech'];
  }
  $('startRun').disabled = true;
  try {
    const run = await api('/admin/benchmarks/runs', {
      method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(body),
    });
    window.manticeNavigate(run.location || `/benchmarks/${run.id}`);
  } catch (error) {
    alert(error.message);
    $('startRun').disabled = false;
  }
}

function summary(run) {
  if (run.suite === 'api-compatibility') {
    const rows = run.result?.results || [];
    const count = status => rows.filter(row => row.status === status).length;
    return [['Supported', count('supported')], ['Unsupported', count('unsupported')], ['Unknown', count('unknown')]];
  }
  return [
    ['HTTP', run.result?.http_status ?? 'Pending'],
    ['Latency', run.result?.latency_ms != null ? `${run.result.latency_ms} ms` : 'Pending'],
    ['Sample count', '1'],
  ];
}

function renderDetail(run) {
  currentRun = run;
  $('runSuite').textContent = suiteLabel(run.suite);
  $('runModel').textContent = run.model;
  const source = run.source_run_id ? ` · source ${run.source_run_id}` : '';
  $('runId').textContent = `${run.id} · created ${date(run.created_at)}${source}`;
  $('runStatus').textContent = run.archived ? `${run.status} · archived` : run.status;
  $('runStatus').className = `status ${run.status}`;
  const percent = run.progress_total ? run.progress_current / run.progress_total * 100 : 0;
  $('progressBar').style.width = `${percent}%`;
  $('progressLabel').textContent = isTerminal(run)
    ? `${run.progress_current} of ${run.progress_total} checks complete`
    : `${run.status} · ${run.progress_current} of ${run.progress_total}`;
  $('runSummary').innerHTML = summary(run).map(([label, value]) => `<article><span>${escapeHtml(label)}</span><strong>${escapeHtml(value)}</strong></article>`).join('');
  $('runConfig').textContent = JSON.stringify(run.config, null, 2);
  $('runResult').textContent = resultText(run);
  $('rerunRun').disabled = !isTerminal(run);
  $('archiveRun').disabled = !isTerminal(run);
  $('archiveRun').textContent = archiveAction(run).label;
}

function stopPolling() {
  if (pollTimer) clearTimeout(pollTimer);
  pollTimer = null;
}

async function pollDetail(id) {
  if (!active) return;
  try {
    const run = await api(`/admin/benchmarks/runs/${encodeURIComponent(id)}`);
    if (!active) return;
    pollAttempts += 1;
    renderDetail(run);
    if (shouldPoll(run, pollAttempts)) {
      pollTimer = setTimeout(() => pollDetail(id), POLL_INTERVAL_MS);
    } else if (!isTerminal(run)) {
      $('pollNotice').textContent = `Automatic updates stopped after ${MAX_POLL_ATTEMPTS} attempts.`;
      $('pollNotice').hidden = false;
    } else {
      $('pollNotice').hidden = true;
      await loadRuns();
    }
  } catch (error) {
    $('pollNotice').textContent = error.message;
    $('pollNotice').hidden = false;
  }
}

function startDetailPolling(id) {
  stopPolling();
  pollAttempts = 0;
  $('pollNotice').hidden = true;
  return pollDetail(id);
}

async function loadDetail(id) {
  $('catalog').classList.add('hidden');
  $('detail').classList.remove('hidden');
  $('currentTitle').textContent = 'Run detail';
  await startDetailPolling(id);
}

async function performRunAction(run, action) {
  if (!isTerminal(run)) throw new Error('Wait for the run to finish');
  if (action === 'rerun') {
    const created = await api(rerunUrl(run.id), { method: 'POST' });
    window.manticeNavigate(created.location || `/benchmarks/${created.id}`);
    return;
  }
  const lifecycle = archiveAction(run);
  const updated = await api(lifecycle.path, { method: lifecycle.method });
  await loadRuns();
  if (currentRun?.id === updated.id) renderDetail(updated);
}

function bindControls() {
  $('suite').addEventListener('change', () => { $('promptField').hidden = $('suite').value !== 'pace'; });
  $('startRun').addEventListener('click', startRun);
  $('newRun').addEventListener('click', () => openDialog('pace'));
  $('refreshRuns').addEventListener('click', loadRuns);
  $('includeArchived').addEventListener('change', loadRuns);
  $('refreshRun').addEventListener('click', () => currentRun && startDetailPolling(currentRun.id));
  $('rerunRun').addEventListener('click', () => currentRun && performRunAction(currentRun, 'rerun').catch(error => alert(error.message)));
  $('archiveRun').addEventListener('click', () => currentRun && performRunAction(currentRun, 'lifecycle').catch(error => alert(error.message)));
  $('runPanel').addEventListener('click', event => {
    const sort = event.target.closest('[data-run-sort]');
    if (sort) { changeSort(runTable, sort.dataset.runSort, ['suiteName', 'model', 'status']); renderRuns(); return; }
    const button = event.target.closest('button[data-run-action]');
    if (!button) return;
    const run = { id: button.dataset.runId, archived: button.dataset.archived === 'true', status: 'succeeded' };
    performRunAction(run, button.dataset.runAction).catch(error => alert(error.message));
  });
  $('runPager').addEventListener('click', event => { const page = event.target.closest('[data-page]'); if (page) { runTable.page = Number(page.dataset.page); renderRuns(); } });
  $('runSearch').addEventListener('input', event => { runTable.query = event.target.value; runTable.page = 1; renderRuns(); });
  document.querySelectorAll('[data-suite]').forEach(button => button.addEventListener('click', () => openDialog(button.dataset.suite)));
}

export async function mount() {
  active = true;
  bindControls();
  const match = location.pathname.match(/^\/benchmarks\/([^/]+)$/);
  try {
    await Promise.all([loadModels(), loadRuns()]);
    if (match && active) await loadDetail(decodeURIComponent(match[1]));
  } catch (error) {
    const runs = $('runs');
    if (runs) runs.textContent = error.message;
  }
}

export function unmount() {
  active = false;
  currentRun = null;
  stopPolling();
  const dialog = $('runDialog');
  if (dialog?.open) dialog.close();
}
