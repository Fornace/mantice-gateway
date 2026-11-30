import {
  circuitOpenCount, money, number,
} from './model.js';
import { mountManagement } from './management.js';
import { confirmAction } from '../shared/confirm.js';
import { renderUsers, renderGroups, renderCircuits } from './render.js';

const state = { report: null, groups: [], range: '15m', sequence: 0, controller: null, userPage: 1, groupPage: 1, circuitPage: 1, userSort: 'requests' };
const byId = id => document.getElementById(id);
let pollTimer = null;
let visibilityHandler = null;
let management = null;

function toast(message) {
  const node = byId('toast');
  if (!node) return;
  node.textContent = message;
  node.classList.add('show');
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => node.classList.remove('show'), 3200);
}

function loginLocation() {
  return `/login?next=${encodeURIComponent(location.pathname + location.search)}`;
}

async function api(path, options = {}) {
  const response = await fetch(path, {
    credentials: 'same-origin',
    ...options,
    headers: { 'content-type': 'application/json', ...(options.headers || {}) },
  });
  if (response.status === 401) {
    location.assign(loginLocation());
    throw new Error('Authentication required');
  }
  const body = await response.json();
  if (!response.ok) throw new Error(body?.error?.message || `Request failed (${response.status})`);
  return body;
}

function setConnection(ok, label) {
  const light = byId('connectionLight');
  const text = byId('connectionLabel');
  if (light) light.className = `status-light${ok ? ' live' : ' error'}`;
  if (text) text.textContent = label;
}

function syncRange() {
  document.querySelectorAll('[data-range]').forEach(button => {
    const active = button.dataset.range === state.range;
    button.classList.toggle('active', active);
    button.setAttribute('aria-pressed', String(active));
  });
  const url = new URL(location.href);
  url.searchParams.set('range', state.range);
  history.replaceState(null, '', url.pathname + url.search);
}

function renderMetrics() {
  const report = state.report;
  byId('metricRequests').textContent = number(report.summary?.recorded_requests);
  byId('metricActive').textContent = number(report.summary?.active_tokens);
  byId('metricCircuits').textContent = number(circuitOpenCount(report));
  const unattributed = Number(report.summary?.unattributed_requests || 0);
  const retired = Number(report.summary?.retired_or_unknown_requests || 0);
  const usage = [...(report.data || []).map(user => user.usage), report.unattributed,
    ...(report.retired_or_unknown_tokens || []).map(token => token.usage)];
  byId('metricCost').textContent = money(usage.reduce((sum, row) => sum + Number(row?.cost_usd || 0), 0));
  const notice = byId('coverageNotice');
  notice.hidden = !(unattributed || retired);
  notice.textContent = unattributed || retired
    ? `${number(unattributed)} unattributed · ${number(retired)} retired-key requests`
    : '';
}

function showUsers() {
  state.userPage = renderUsers(state.report, state.groups, state.userPage, state.userSort);
}
function showGroups() {
  state.groupPage = renderGroups(state.report, state.groups, state.groupPage);
}
function showCircuits() {
  state.circuitPage = renderCircuits(state.report, state.circuitPage);
}
function render() {
  renderMetrics();
  showUsers();
  showGroups();
  showCircuits();
}

function selectTab(tab, focus = false) {
  document.querySelectorAll('[data-users-tab]').forEach(button => {
    const selected = button.dataset.usersTab === tab;
    button.setAttribute('aria-selected', String(selected));
    button.tabIndex = selected ? 0 : -1;
    if (selected && focus) button.focus();
  });
  document.querySelectorAll('[data-users-panel]').forEach(panel => {
    panel.hidden = panel.dataset.usersPanel !== tab;
  });
  const url = new URL(location.href);
  if (tab === 'accounts') url.searchParams.delete('tab');
  else url.searchParams.set('tab', tab);
  history.replaceState(null, '', url.pathname + url.search);
}

async function load(showToast = false) {
  const sequence = ++state.sequence;
  state.controller?.abort();
  state.controller = new AbortController();
  setConnection(false, 'Loading');
  try {
    const [report, groups] = await Promise.all([
      api(`/admin/users?range=${encodeURIComponent(state.range)}`, { signal: state.controller.signal }),
      api('/admin/groups', { signal: state.controller.signal }),
    ]);
    if (sequence !== state.sequence) return;
    state.report = report;
    state.groups = groups.data || [];
    setConnection(true, 'Live');
    render();
    if (showToast) toast('Usage refreshed.');
  } catch (error) {
    if (error.name === 'AbortError') return;
    setConnection(false, 'Unavailable');
    toast(error.message);
  }
}

function findUser(id) { return (state.report.data || []).find(user => user.id === id); }
function findToken(fingerprint) {
  return (state.report.data || []).flatMap(user => user.tokens || [])
    .find(token => token.fingerprint === fingerprint);
}
function findGroup(id) { return state.groups.find(group => group.id === id); }
async function remove(path, prompt, message) {
  if (!await confirmAction(prompt, { title: 'Delete', confirmLabel: 'Delete' })) return;
  try { await api(path, { method: 'DELETE' }); await load(false); toast(message); }
  catch (error) { toast(error.message); }
}
async function toggleToken(token) {
  try {
    await api(`/admin/tokens/${encodeURIComponent(token.fingerprint)}`, {
      method: 'PATCH', body: JSON.stringify({ enabled: !token.enabled }),
    });
    await load(false); toast(`Token ${token.enabled ? 'disabled' : 'enabled'}.`);
  } catch (error) { toast(error.message); }
}

function handleActions(event) {
  if (!state.report) return;
  if (event.target.closest('[data-user-action], [data-token-action], [data-group-action]')) event.preventDefault();
  const userButton = event.target.closest('[data-user-action]');
  const tokenButton = event.target.closest('[data-token-action]');
  const groupButton = event.target.closest('[data-group-action]');
  if (userButton) {
    const user = findUser(userButton.dataset.user);
    if (userButton.dataset.userAction === 'edit') management.openUser(user);
    else if (userButton.dataset.userAction === 'token') management.openToken(user);
    else remove(`/admin/users/${encodeURIComponent(user.id)}`, `Delete ${user.name} and all of their tokens? Usage history stays available as retired activity.`, 'User deleted.');
  } else if (tokenButton) {
    const token = findToken(tokenButton.dataset.token);
    const user = findUser(token.user_id);
    if (tokenButton.dataset.tokenAction === 'edit') management.openToken(user, token);
    else if (tokenButton.dataset.tokenAction === 'toggle') toggleToken(token);
    else remove(`/admin/tokens/${encodeURIComponent(token.fingerprint)}`, `Delete token ${token.label}? Usage history stays available as retired activity.`, 'Token deleted.');
  } else if (groupButton) {
    const group = findGroup(groupButton.dataset.group);
    if (groupButton.dataset.groupAction === 'edit') management.openGroup(group);
    else remove(`/admin/groups/${encodeURIComponent(group.id)}`, `Delete group ${group.name}? Members must be moved first.`, 'Group deleted.');
  }
}

function bindControls() {
  const tabs = [...document.querySelectorAll('[data-users-tab]')];
  tabs.forEach((button, index) => {
    button.addEventListener('click', () => selectTab(button.dataset.usersTab));
    button.addEventListener('keydown', event => {
      const offsets = { ArrowRight: 1, ArrowLeft: -1, Home: -index, End: tabs.length - 1 - index };
      if (!(event.key in offsets)) return;
      event.preventDefault();
      selectTab(tabs[(index + offsets[event.key] + tabs.length) % tabs.length].dataset.usersTab, true);
    });
  });
  for (const button of document.querySelectorAll('[data-range]')) {
    button.addEventListener('click', () => {
      state.range = button.dataset.range;
      state.userPage = 1; state.circuitPage = 1;
      syncRange();
      load(true);
    });
  }
  byId('searchInput').addEventListener('input', () => { state.userPage = 1; if (state.report) showUsers(); });
  byId('userSort').addEventListener('change', event => { state.userSort = event.target.value; state.userPage = 1; if (state.report) showUsers(); });
  const baseEl = byId('gatewayBaseUrl');
  const baseUrl = `${location.origin}/v1`;
  if (baseEl) baseEl.textContent = baseUrl;
  byId('copyBaseUrlBtn')?.addEventListener('click', async () => {
    await navigator.clipboard?.writeText(baseUrl);
    toast('Copied gateway URL');
  });
  byId('refreshButton').addEventListener('click', () => load(true));
  byId('addUserButton').addEventListener('click', () => management.openUser());
  byId('addGroupButton').addEventListener('click', () => management.openGroup());
  byId('userList').addEventListener('click', handleActions);
  byId('groupList').addEventListener('click', handleActions);
  document.querySelectorAll('[data-users-pager]').forEach(pager => pager.addEventListener('click', event => {
    const control = event.target.closest('[data-page]');
    if (!control) return;
    const table = control.dataset.table;
    if (table === 'users') { state.userPage = Number(control.dataset.page); showUsers(); }
    if (table === 'groups') { state.groupPage = Number(control.dataset.page); showGroups(); }
    if (table === 'circuits') { state.circuitPage = Number(control.dataset.page); showCircuits(); }
  }));
}

export async function mount() {
  management = mountManagement({
    api,
    escape: value => String(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('"', '&quot;'),
    groups: () => state.groups,
    users: () => state.report?.data || [],
    reload: async message => { await load(false); toast(message); },
    toast,
  });
  const requestedRange = new URLSearchParams(location.search).get('range');
  if (['15m', '1h', '6h', '24h', '7d', 'all'].includes(requestedRange)) state.range = requestedRange;
  bindControls();
  const tab = new URLSearchParams(location.search).get('tab');
  selectTab(['groups', 'circuits'].includes(tab) ? tab : 'accounts');
  syncRange();
  await load(false);
  visibilityHandler = () => { if (!document.hidden) load(false); };
  document.addEventListener('visibilitychange', visibilityHandler);
  pollTimer = setInterval(() => { if (!document.hidden) load(false); }, 15000);
}

export function unmount() {
  state.controller?.abort();
  if (pollTimer) { clearInterval(pollTimer); pollTimer = null; }
  if (visibilityHandler) { document.removeEventListener('visibilitychange', visibilityHandler); visibilityHandler = null; }
}
