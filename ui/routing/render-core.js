import { byId, button, renderInto, element, formatLatency } from './dom.js';
import { executionStages } from './execution-chain.js';
import {
  state, currentConfig, selectedRoute, selectedGroup, groupDeployments, deploymentHealth, providerFor, validateDraft,
  getRouteProviderGroup,
} from './store.js';
import { renderArena } from './render-arena.js';
import { renderEvents, renderInspector } from './render-events.js';

function routeHealth(route) {
  const g = state.routing?.model_groups?.find(group => group.name === route.target);
  const isGroupDisabled = Boolean(g && !g.enabled);
  const deployments = groupDeployments(route.target, state.routing);
  const active = deployments.filter(item => item.enabled && providerFor(item)?.enabled !== false);
  const eligible = active.filter(item => deploymentHealth(item).eligible).length;
  const quarantined = active.filter(item => Boolean(deploymentHealth(item).circuit)).length;
  return { enabled: active.length, eligible, quarantined, disabled: isGroupDisabled };
}

function routeMode(route) {
  const g = state.routing?.model_groups?.find(group => group.name === route.target);
  return g?.mode || 'chat';
}

export function renderRouteList() {
  renderInto(byId('routeList'), buildRouteList);
}

function buildRouteList(list) {
  const query = byId('routeSearch').value.trim().toLocaleLowerCase();
  const allRoutes = state.routes;
  const currentFilter = state.routeFilter || 'all';
  const chatCount = allRoutes.filter(r => routeMode(r) === 'chat').length;
  const mediaCount = allRoutes.filter(r => ['image', 'video', 'audio'].includes(routeMode(r))).length;
  const warnCount = allRoutes.filter(r => routeHealth(r).quarantined > 0).length;

  const chips = byId('routeFilterBar');
  if (chips) {
    const allChip = chips.querySelector('[data-route-filter="all"]');
    const chatChip = chips.querySelector('[data-route-filter="chat"]');
    const mediaChip = chips.querySelector('[data-route-filter="media"]');
    const warnChip = chips.querySelector('[data-route-filter="warn"]');
    if (allChip) allChip.textContent = `All (${allRoutes.length})`;
    if (chatChip) chatChip.textContent = `Chat (${chatCount})`;
    if (mediaChip) mediaChip.textContent = `Media (${mediaCount})`;
    if (warnChip) warnChip.textContent = `Alerts (${warnCount})`;
  }

  const routes = allRoutes.filter(route => {
    const mode = routeMode(route);
    if (currentFilter === 'chat' && mode !== 'chat') return false;
    if (currentFilter === 'media' && !['image', 'video', 'audio'].includes(mode)) return false;
    if (currentFilter === 'warn' && routeHealth(route).quarantined === 0) return false;
    return `${route.name} ${route.target}`.toLocaleLowerCase().includes(query);
  });

  if (!routes.length) {
    list.append(element('p', { className: 'empty-copy', text: 'No routes match this filter.' }));
    return;
  }
  const groups = {};
  for (const route of routes) {
    const groupName = getRouteProviderGroup(route, state.routing, state.providers);
    if (!groups[groupName]) {
      groups[groupName] = [];
    }
    groups[groupName].push(route);
  }
  const groupNames = Object.keys(groups).sort((a, b) => {
    if (a === 'Alias Groups') return 1;
    if (b === 'Alias Groups') return -1;
    return a.localeCompare(b);
  });
  state.collapsedRouteGroups ||= new Set();
  for (const groupName of groupNames) {
    const isCollapsed = state.collapsedRouteGroups.has(groupName);
    list.append(element('div', {
      className: `route-group-header${isCollapsed ? ' collapsed' : ''}`,
      text: `${groupName} (${groups[groupName].length})`,
      'data-toggle-collapse': groupName,
      title: 'Click to toggle section',
    }));
    if (isCollapsed) continue;
    for (const route of groups[groupName]) {
      const health = routeHealth(route);
      const label = health.disabled
        ? 'Disabled'
        : (health.quarantined
          ? `${health.quarantined} quarantined`
          : `${health.eligible} available`);
      const routeButton = button('', {
        className: `route-button${route.name === state.selected ? ' active' : ''}${health.disabled ? ' disabled' : ''}`,
        'data-select-route': route.name,
        'aria-pressed': String(route.name === state.selected),
        'aria-label': `${route.name}, ${label}`,
      });
      routeButton.append(
        element('span', { className: 'route-button-top' }, [
          element('span', { className: 'route-name', text: route.name }),
          element('span', { className: `tag${health.disabled ? ' warn' : ''}`, text: health.disabled ? 'disabled' : route.kind }),
        ]),
        element('span', { className: 'route-target', text: `Resolves to ${route.target}` }),
        element('span', { className: 'route-button-meta' }, [
          element('span', { className: `route-health${health.quarantined || health.disabled ? ' warn' : ''}` }),
          `${label} · ${(state.routing?.fallbacks?.[route.target] || []).length} fallback paths`,
        ]),
      );
      list.append(routeButton);
    }
  }
}

export function renderHud() {
  byId('metricActive').textContent = state.metrics.active.toLocaleString();
  byId('metricSuccess').textContent = state.metrics.success.toLocaleString();
  byId('metricErrors').textContent = state.metrics.errors.toLocaleString();
  byId('metricFailovers').textContent = state.metrics.failovers.toLocaleString();
  byId('metricLag').textContent = formatLatency(state.metrics.lag);
  byId('pauseButton').setAttribute('aria-pressed', String(state.paused));
  byId('pauseButton').title = state.paused ? 'Resume' : 'Pause';
  byId('pauseButton').setAttribute('aria-label', state.paused ? 'Resume' : 'Pause');
  byId('replayButton').disabled = !state.events.length || state.replaying;
}

function renderSaveBar() {
  const bar = byId('draftBar');
  const validation = validateDraft();
  const status = byId('saveState');
  const message = byId('draftMessage');
  if (state.saveStatus === 'conflict') status.textContent = 'Conflict';
  else if (state.saveStatus === 'error') status.textContent = 'Not saved';
  else if (state.saving || state.dirty) status.textContent = 'Saving';
  else status.textContent = 'Saved';
  message.textContent = validation && state.dirty ? validation : state.saveMessage;
  bar.hidden = state.saveStatus === 'saved' && !state.dirty && !validation;
}

function renderRouteHeader() {
  const route = selectedRoute();
  const stageCount = route ? executionStages(route.target, currentConfig()).length : 0;
  byId('arenaTitle').textContent = route?.name || 'Select a route';
  byId('routeResolution').textContent = route
    ? `Resolves to ${route.target} · ${stageCount} stage${stageCount === 1 ? '' : 's'}`
    : 'Live events will appear here.';
  byId('addDeploymentButton').hidden = !route;
  byId('addDeploymentButton').disabled = !route || state.recovering;
  const toggleWrap = byId('routeEnabledToggle');
  if (toggleWrap) {
    const group = route && route.kind !== 'alias' ? selectedGroup() : null;
    toggleWrap.hidden = !group;
    byId('routeEnabled').checked = Boolean(group?.enabled);
    byId('routeEnabled').disabled = state.recovering;
  }
  const statsUrl = new URL('/statistics', location.origin);
  if (route) statsUrl.searchParams.set('route', route.name);
  byId('statsLink').href = statsUrl.pathname + statsUrl.search;
}

export function renderAll() {
  renderHud();
  renderSaveBar();
  renderRouteHeader();
  renderRouteList();
  renderArena();
  renderEvents();
  renderInspector();
}

export function renderLive() {
  renderHud();
  renderEvents();
}
