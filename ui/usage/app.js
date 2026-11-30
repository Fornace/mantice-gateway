/* Selected-range usage and current quota counters. */
import { byId } from '../routing/dom.js';
import { RANGES } from './format.js';
import { blockedAccounts, renderMetrics, renderBlocked } from './render.js';
import {
  handleUsageClick, handleUsageInput, renderBurn, renderModels, renderTokens, resetUsageTables,
} from './tables.js';

const POLL_MS = 20000;
const TABS = ['accounts', 'models', 'tokens', 'blocked'];

const api = path => window.manticeApi(path);

let selectedRange = '24h';
let selectedTab = 'accounts';
let allTimeCost = 0;
let pollTimer = null;
let active = false;
let inFlight = false;

function syncRangeButtons() {
  document.querySelectorAll('[data-usage-range]').forEach(button => {
    button.setAttribute('aria-pressed', button.dataset.usageRange === selectedRange ? 'true' : 'false');
  });
}

function syncTabs() {
  document.querySelectorAll('[data-usage-tab]').forEach(button => {
    button.setAttribute('aria-selected', button.dataset.usageTab === selectedTab ? 'true' : 'false');
  });
  document.querySelectorAll('[data-usage-panel]').forEach(panel => {
    panel.hidden = panel.dataset.usagePanel !== selectedTab;
  });
}

function rememberState() {
  if (location.pathname !== '/usage') return;
  const url = new URL(location.href);
  url.searchParams.set('range', selectedRange);
  url.searchParams.set('tab', selectedTab);
  history.replaceState(null, '', url.pathname + url.search);
}

async function refresh({ announce = false } = {}) {
  if (!active || inFlight) return;
  inFlight = true;
  byId('usageRanges')?.toggleAttribute('aria-busy', true);
  const requested = selectedRange;
  try {
    const [range, circuits] = await Promise.all([
      api(`/admin/stats/range?range=${encodeURIComponent(requested)}&include_tokens=1`),
      api('/admin/route-circuits'),
    ]);
    if (!active || requested !== selectedRange) return;
    if (!Array.isArray(range.token_stats)) throw new Error('Per-key usage is unavailable');

    const blocked = blockedAccounts(circuits);
    renderMetrics({ range, rangeKey: requested, allTimeCost, blocked });
    renderBlocked(blocked);
    renderBurn(range.provider_stats);
    renderModels(range.deployment_stats);
    renderTokens(range.token_stats);
    document.querySelectorAll('.usage-metrics, [data-usage-panel]').forEach(node => { node.removeAttribute('inert'); });
    if (announce) window.manticeToast?.(`Usage for ${requested} loaded.`);
  } catch (error) {
    const meta = byId('usageMeta');
    if (meta) meta.textContent = `Usage unavailable · ${error.message}`;
    if (announce) window.manticeToast?.(error.message);
  } finally {
    inFlight = false;
    byId('usageRanges')?.toggleAttribute('aria-busy', false);
    if (active && requested !== selectedRange) refresh();
  }
}

function chooseRange(range) {
  if (!RANGES.includes(range) || range === selectedRange) return;
  selectedRange = range;
  syncRangeButtons();
  byId('usageMeta').textContent = `Loading ${range}…`;
  document.querySelectorAll('.usage-metrics, [data-usage-panel]').forEach(node => { node.setAttribute('inert', ''); });
  rememberState();
  refresh({ announce: true });
}

function chooseTab(tab) {
  if (!TABS.includes(tab) || tab === selectedTab) return;
  selectedTab = tab;
  syncTabs();
  rememberState();
}

function onUsageClick(event) {
  const rangeBtn = event.target.closest('[data-usage-range]');
  if (rangeBtn) {
    chooseRange(rangeBtn.dataset.usageRange);
    return;
  }
  const tabBtn = event.target.closest('[data-usage-tab]');
  if (tabBtn) {
    chooseTab(tabBtn.dataset.usageTab);
    return;
  }
  handleUsageClick(event);
}

/* All-time spend sits next to a windowed figure as context; it does not need
   20s freshness, and the query behind it scans the whole usage table. */
async function loadAllTimeCost() {
  allTimeCost = await api('/admin/stats').then(stats => stats.cost_usd).catch(() => 0);
}

export async function mount(root, ctx) {
  active = true;
  resetUsageTables();
  const requested = ctx?.query?.get('range');
  selectedRange = RANGES.includes(requested) ? requested : '24h';
  const requestedTab = ctx?.query?.get('tab');
  selectedTab = TABS.includes(requestedTab) ? requestedTab : 'accounts';
  syncRangeButtons();
  syncTabs();
  rememberState();
  root.addEventListener('click', onUsageClick);
  root.addEventListener('input', handleUsageInput);
  await Promise.all([loadAllTimeCost(), refresh()]);
  pollTimer = setInterval(() => { if (!document.hidden) refresh(); }, POLL_MS);
}

export function unmount() {
  active = false;
  if (pollTimer) clearInterval(pollTimer);
  pollTimer = null;
}
