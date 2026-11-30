import { api, byId, notice, setConnection, toast } from './dom.js';
import { iconSvg } from '../shared/icons.js';
import { confirmAction } from '../shared/confirm.js';
import {
  state, applySnapshot, applyEnrichment, chooseInitialRoute, emit, selectedRoute, setSelectedRoute,
} from './store.js';
import { renderAll, renderLive, renderRouteList } from './render-core.js';
import { renderEvents } from './render-events.js';
import { updateCountdowns } from './render-arena.js';
import { bindProviderControls } from './provider-controls.js';
import { bindEditor } from './editor.js';
import { bindPointerDrag } from './drag.js';
import { setPaused, startLiveEvents, stopLiveEvents } from './live.js';
import { bindOrbs, clearOrbs, replayEvents } from './orbs.js';
import { bindRouteCreate } from './route-create.js';
import { showDeploymentDialog } from './destinations.js';
import { bindDeploymentEditor } from './deployment-editor.js';
import { bindProviderSwitch } from './provider-switch.js';

let loading = false;
let liveRenderFrame = 0;
let controller = null;
let countdownTimer = null;
let pendingSnapshot = false;
let pendingCircuits = false;
let polling = false;
let panels = [];

function renderPanels() {
  for (const panel of panels) panel.render?.();
}

function destroyPanels() {
  for (const panel of panels) panel.destroy?.();
  panels = [];
}

function resetLiveState() {
  state.events = [];
  state.queuedEvents = [];
  state.requests = new Map();
  state.metrics = { active: 0, success: 0, errors: 0, failovers: 0, lag: null };
  state.nextSequence = 0;
  state.paused = false;
  state.replaying = false;
  state.streamErrors = 0;
  state.selected = null;
  state.selectedEvent = null;
  state.selectedDeployment = null;
}

function scheduleLiveRender() {
  if (liveRenderFrame) return;
  liveRenderFrame = requestAnimationFrame(() => {
    liveRenderFrame = 0;
    renderLive();
  });
}

async function loadConfiguration() {
  if (loading || state.dirty || state.saving || state.recovering) {
    pendingSnapshot = true;
    return;
  }
  pendingSnapshot = false;
  const activeController = controller;
  const initialRevision = state.routing?.revision;
  const read = path => api(path, { signal: activeController.signal });
  loading = true;
  byId('refreshButton').disabled = true;
  setRefreshBusy(true);
  setConnection('loading', 'Loading routing');
  try {
    const [routing, providers, circuits] = await Promise.all([
      read('/admin/routing'),
      read('/admin/providers'),
      read('/admin/route-circuits'),
    ]);
    if (activeController.signal.aborted || state.dirty || state.saving || state.recovering
      || state.routing?.revision !== initialRevision) {
      pendingSnapshot = true;
      return;
    }
    const previous = state.selected;
    applySnapshot(routing, providers, circuits);
    chooseInitialRoute(previous);
    state.connected = true;
    notice('');
    setConnection('live', `Live · ${Math.round(state.quarantineSeconds / 60)}m quarantine`);
    renderAll();
    renderPanels();
    loadEnrichment(activeController.signal);
  } catch (error) {
    if (activeController.signal.aborted) return;
    state.connected = false;
    setConnection('error', 'Routing unavailable');
    notice(`Could not load routing: ${error.message}`);
  } finally {
    if (controller !== activeController) return;
    loading = false;
    const button = byId('refreshButton');
    if (button) button.disabled = false;
    setRefreshBusy(false);
    flushPendingUpdates();
  }
}

async function loadEnrichment(signal) {
  try {
    const [discovery, modelCards, rangeStats] = await Promise.all([
      api('/admin/discovery', { signal }).catch(() => null),
      api('/admin/model-cards', { signal }).catch(() => null),
      api('/admin/stats/range?range=24h', { signal }).catch(() => null),
      ...(globalThis.MANTICE_PLUGINS || []).map(plugin => plugin.loadRoutingDetails?.({ api, signal })),
    ]);
    if (signal.aborted || state.dirty || state.saving || state.recovering) return;
    applyEnrichment({ discovery, modelCards, rangeStats });
    renderAll();
  } catch {
    // Non-blocking enrichment
  }
}

function flushPendingUpdates() {
  if (!controller || loading || state.dirty || state.saving || state.recovering) return;
  if (pendingSnapshot) queueMicrotask(loadConfiguration);
  else if (pendingCircuits) queueMicrotask(refreshCircuits);
}

function setRefreshBusy(busy) {
  const button = byId('refreshButton');
  if (!button) return;
  if (busy) {
    button.dataset.busy = 'true';
    button.innerHTML = iconSvg('spinner');
  } else {
    delete button.dataset.busy;
    button.innerHTML = iconSvg('refresh');
  }
}

async function refreshCircuits() {
  if (!controller) return;
  if (polling || loading) { pendingCircuits = true; return; }
  pendingCircuits = false;
  const activeController = controller;
  polling = true;
  try {
    const circuits = await api('/admin/route-circuits', { signal: activeController.signal });
    if (activeController.signal.aborted) return;
    const next = circuits.data || [];
    const previousSignature = circuitSignature(state.circuits);
    state.circuits = next;
    state.circuitLoadedAt = Date.now();
    state.quarantineSeconds = Number(circuits.configured_ttl_seconds || state.quarantineSeconds);
    if (circuitSignature(next) !== previousSignature) emit('render');
  } catch (error) {
    if (!activeController.signal.aborted) notice(`Routing refresh failed: ${error.message}`);
  } finally {
    if (controller === activeController) {
      polling = false;
      flushPendingUpdates();
    }
  }
}

function circuitSignature(circuits) {
  return JSON.stringify((circuits || []).map(circuit => JSON.stringify({
    deployment_ids: [...(circuit.deployment_ids || [])].sort(),
    provider_id: circuit.provider_id,
    upstream_model: circuit.upstream_model,
    state: circuit.state,
    failure_kind: circuit.failure_kind,
    http_status: circuit.http_status,
    reason: circuit.reason,
    diagnosis: circuit.diagnosis,
    expires_at: circuit.expires_at,
    failure_count: circuit.failure_count,
    affected_routes: [...(circuit.affected_routes || [])].sort(),
  })).sort());
}

function renderClearQuarantinesButton() {
  const btn = byId('clearQuarantinesButton');
  if (!btn) return;
  const hasQuarantines = (state.circuits || []).some(
    c => c.state === 'open' || c.state === 'half_open' || c.state === 'probe_ready'
  );
  btn.disabled = !hasQuarantines;
}

function bindControls() {
  byId('routeSearch').addEventListener('input', renderRouteList);
  byId('refreshButton').addEventListener('click', loadConfiguration);
  byId('clearQuarantinesButton').addEventListener('click', async () => {
    if (!await confirmAction('Clear all active route circuit quarantines?', { title: 'Clear quarantines', confirmLabel: 'Clear', danger: false })) return;
    try {
      await api('/admin/route-circuits/clear', { method: 'POST' });
      toast('Quarantines cleared.');
      await loadConfiguration();
    } catch (error) {
      toast(`Failed to clear quarantines: ${error.message}`);
    }
  });
  byId('pauseButton').addEventListener('click', () => setPaused(!state.paused));
  byId('speedSelect').addEventListener('change', event => {
    const speed = Number(event.target.value);
    if (Number.isFinite(speed) && speed > 0) state.speed = speed;
  });
  byId('replayButton').addEventListener('click', async () => {
    clearOrbs();
    await replayEvents();
    if (!state.paused) setPaused(false);
    toast('Replay complete.');
  });
  byId('routeFilterBar')?.addEventListener('click', event => {
    const chip = event.target.closest('[data-route-filter]');
    if (!chip) return;
    byId('routeFilterBar').querySelectorAll('.route-chip').forEach(c => c.classList.remove('active'));
    chip.classList.add('active');
    state.routeFilter = chip.dataset.routeFilter;
    renderRouteList();
  });
  byId('routeList')?.addEventListener('click', event => {
    const header = event.target.closest('[data-toggle-collapse]');
    if (header) {
      const name = header.dataset.toggleCollapse;
      state.collapsedRouteGroups ||= new Set();
      if (state.collapsedRouteGroups.has(name)) {
        state.collapsedRouteGroups.delete(name);
      } else {
        state.collapsedRouteGroups.add(name);
      }
      renderRouteList();
    }
  });
  byId('toggleCompactView')?.addEventListener('click', () => {
    const arena = byId('routeArena');
    if (!arena) return;
    arena.classList.toggle('compact-mode');
    const btn = byId('toggleCompactView');
    if (btn) btn.classList.toggle('active', arena.classList.contains('compact-mode'));
  });
  byId('eventScopeFilter')?.addEventListener('change', renderEvents);
  byId('eventOutcomeFilter')?.addEventListener('change', renderEvents);
  byId('clearEventsButton')?.addEventListener('click', () => {
    state.events = [];
    renderEvents();
  });
}

function bindStateEvents(signal) {
  document.addEventListener('mantice:circuits-changed', refreshCircuits, { signal });
  document.addEventListener('mantice:render', flushPendingUpdates, { signal });
  document.addEventListener('mantice:refresh-requested', loadConfiguration, { signal });
  document.addEventListener('mantice:render', renderAll, { signal });
  document.addEventListener('mantice:render', renderPanels, { signal });
  document.addEventListener('mantice:render', renderClearQuarantinesButton, { signal });
  document.addEventListener('mantice:live-update', scheduleLiveRender, { signal });
  document.addEventListener('mantice:replay-finished', scheduleLiveRender, { signal });
  window.addEventListener('pagehide', () => {
    stopLiveEvents();
    destroyPanels();
  }, { signal });
}

/* Select the group before opening its destination dialog, including private
   groups. Retain route= on refresh, but consume the one-shot add parameter. */
function maybeOpenDestinationFromQuery() {
  const params = new URLSearchParams(location.search);
  if (params.get('add') !== 'destination') return;
  const group = params.get('group') || selectedRoute()?.target;
  if (!state.draft || !group) return;
  if (!state.draft.model_groups.some(item => item.name === group)) {
    notice(`Route ${group} was not found.`);
    return;
  }
  params.delete('add');
  params.delete('group');
  history.replaceState(null, '', `${location.pathname}${params.size ? `?${params}` : ''}`);
  setSelectedRoute(group);
  showDeploymentDialog({ group });
}

export async function mount() {
  resetLiveState();
  controller = new AbortController();
  const mount = byId('routingPluginPanels');
  panels = (globalThis.MANTICE_PLUGINS || []).map(plugin => plugin.mountRoutingPanels?.(mount)).filter(Boolean);
  bindControls();
  bindEditor(controller.signal);
  bindProviderControls(controller.signal);
  bindRouteCreate(controller.signal);
  bindDeploymentEditor(controller.signal);
  bindProviderSwitch(controller.signal);
  bindPointerDrag(controller.signal);
  bindOrbs(controller.signal);
  bindStateEvents(controller.signal);
  await loadConfiguration();
  maybeOpenDestinationFromQuery();
  startLiveEvents();
  countdownTimer = setInterval(updateCountdowns, 1000);
}

export function unmount() {
  controller?.abort();
  controller = null;
  loading = false;
  polling = false;
  pendingSnapshot = false;
  pendingCircuits = false;
  stopLiveEvents();
  destroyPanels();
  clearOrbs();
  if (liveRenderFrame) { cancelAnimationFrame(liveRenderFrame); liveRenderFrame = 0; }
  if (countdownTimer) { clearInterval(countdownTimer); countdownTimer = null; }
}
