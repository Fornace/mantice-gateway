import { button, byId, element, formatLatency, renderInto } from './dom.js';
import {
  state, currentConfig, deploymentHealth, selectedRoute,
} from './store.js';
import { renderSetupStrip } from './setup-strip.js';
import { renderRouteHeader } from './route-header.js';
import { renderArena } from './render-arena.js';
import { renderEvents, renderInspector } from './render-events.js';

export { renderRouteHeader };

let renderedInflight = new Map();

function buildRouteIndexes(config) {
  const groupsByName = new Map();
  for (const group of config?.model_groups || []) groupsByName.set(group.name, group);
  const deploymentsByGroup = new Map();
  for (const deployment of config?.deployments || []) {
    let list = deploymentsByGroup.get(deployment.model_group);
    if (!list) { list = []; deploymentsByGroup.set(deployment.model_group, list); }
    list.push(deployment);
  }
  const aliasesByTarget = new Map();
  for (const [alias, target] of Object.entries(config?.aliases || {})) {
    let list = aliasesByTarget.get(target);
    if (!list) { list = []; aliasesByTarget.set(target, list); }
    list.push(alias);
  }
  const healthByTarget = new Map();
  for (const [name, group] of groupsByName) {
    const deployments = deploymentsByGroup.get(name) || [];
    let healthy = 0;
    let warned = 0;
    for (const deployment of deployments) {
      const h = deploymentHealth(deployment);
      if (h.eligible) healthy++;
      if (h.tone === 'warn') warned++;
    }
    const enabled = group.enabled !== false;
    healthByTarget.set(name, {
      deployments,
      healthy,
      warned,
      enabled,
      mode: group.mode || 'chat',
      tone: !enabled ? 'quiet' : warned ? 'warn' : healthy ? 'good' : 'quiet',
    });
  }
  return { deploymentsByGroup, aliasesByTarget, healthByTarget };
}

function emptyHealth() {
  return { deployments: [], healthy: 0, warned: 0, enabled: true, mode: 'chat', tone: 'quiet' };
}

function activeCountByRoute() {
  const byModel = new Map();
  const byGroup = new Map();
  for (const req of state.activeRequests.values()) {
    if (req.model) byModel.set(req.model, (byModel.get(req.model) || 0) + 1);
    if (req.group) byGroup.set(req.group, (byGroup.get(req.group) || 0) + 1);
  }
  const counts = new Map();
  if (!byModel.size && !byGroup.size) return counts;
  for (const route of state.routes) {
    const count = route.kind === 'alias'
      ? (byModel.get(route.name) || 0)
      : Math.max(byModel.get(route.name) || 0, byGroup.get(route.target) || 0);
    if (count > 0) counts.set(route.name, count);
  }
  return counts;
}

function routeMatchesQuery(route, query, indexes) {
  if (!query) return true;
  if (route.name.toLocaleLowerCase().includes(query)) return true;
  if (route.target.toLocaleLowerCase().includes(query)) return true;
  const aliases = indexes.aliasesByTarget.get(route.target) || [];
  if (aliases.some(alias => alias.toLocaleLowerCase().includes(query))) return true;
  const deps = indexes.deploymentsByGroup.get(route.target) || [];
  return deps.some(d =>
    String(d.upstream_model || '').toLocaleLowerCase().includes(query)
    || String(d.provider_id || '').toLocaleLowerCase().includes(query));
}

export function renderRouteList() {
  renderInto(byId('routeList'), buildRouteList);
}

function buildRouteList(container) {
  const config = currentConfig();
  const indexes = buildRouteIndexes(config);
  const query = byId('routeSearch')?.value.trim().toLocaleLowerCase() || '';
  const filter = state.routeFilter || 'all';
  const collapsed = state.collapsedRouteGroups || new Set();
  const activeCounts = activeCountByRoute();
  renderedInflight = new Map();

  const totalBadge = byId('routeTotalCount');
  if (totalBadge) totalBadge.textContent = String(state.routes.length);

  let chatCount = 0;
  let mediaCount = 0;
  let alertCount = 0;
  let disabledCount = 0;
  for (const r of state.routes) {
    const h = indexes.healthByTarget.get(r.target) || emptyHealth();
    if (h.mode === 'chat' || h.mode === 'hybrid') chatCount++;
    else mediaCount++;
    if (h.warned > 0) alertCount++;
    if (!h.enabled) disabledCount++;
  }
  const chips = byId('routeFilterBar');
  if (chips) {
    chips.querySelector('[data-route-filter="all"]').textContent = `All ${state.routes.length}`;
    chips.querySelector('[data-route-filter="chat"]').textContent = `Chat ${chatCount}`;
    chips.querySelector('[data-route-filter="media"]').textContent = `Media ${mediaCount}`;
    const alertChip = chips.querySelector('[data-route-filter="alerts"]');
    if (alertChip) {
      alertChip.textContent = alertCount ? `Alerts ${alertCount}` : 'Alerts';
      alertChip.classList.toggle('has-alerts', alertCount > 0);
    }
    const offChip = chips.querySelector('[data-route-filter="disabled"]');
    if (offChip) offChip.textContent = disabledCount ? `Off ${disabledCount}` : 'Off';
  }

  const routes = state.routes.filter(route => {
    if (!routeMatchesQuery(route, query, indexes)) return false;
    const h = indexes.healthByTarget.get(route.target) || emptyHealth();
    if (filter === 'chat') {
      if (h.mode !== 'chat' && h.mode !== 'hybrid') return false;
    } else if (filter === 'media') {
      if (h.mode === 'chat' || h.mode === 'hybrid') return false;
    } else if (filter === 'alerts') {
      if (h.warned === 0) return false;
    } else if (filter === 'disabled') {
      if (h.enabled) return false;
    }
    return true;
  });

  if (!routes.length) {
    container.append(element('div', { className: 'empty', text: 'No routes match this filter.' }));
    return;
  }

  const groups = new Map();
  for (const route of routes) {
    let groupName = 'Other';
    if (route.kind === 'alias') {
      groupName = 'Aliases';
    } else {
      const deps = indexes.deploymentsByGroup.get(route.target) || [];
      const firstProvider = deps.find(d => d.enabled)?.provider_id || deps[0]?.provider_id || '';
      if (firstProvider) groupName = firstProvider.split(/[-_]/)[0].toUpperCase();
    }
    if (!groups.has(groupName)) groups.set(groupName, []);
    groups.get(groupName).push(route);
  }

  const sortedGroupKeys = [...groups.keys()].sort((a, b) => {
    if (a === 'Aliases') return 1;
    if (b === 'Aliases') return -1;
    if (a === 'Other') return 1;
    if (b === 'Other') return -1;
    return a.localeCompare(b);
  });

  for (const groupName of sortedGroupKeys) {
    const groupRoutes = groups.get(groupName);
    const isCollapsed = !query && collapsed.has(groupName);
    let groupWarned = 0;
    for (const r of groupRoutes) {
      if ((indexes.healthByTarget.get(r.target)?.warned || 0) > 0) groupWarned++;
    }

    const section = element('div', {
      className: `route-group-section${isCollapsed ? ' collapsed' : ''}`,
      'data-render-key': `group:${groupName}`,
    });
    const header = button('', {
      className: 'route-group-header',
      'data-toggle-collapse': groupName,
      'aria-expanded': String(!isCollapsed),
    });
    header.append(
      element('span', { className: 'route-group-chevron', text: isCollapsed ? '▸' : '▾' }),
      element('span', { className: 'route-group-label', text: groupName }),
      element('span', { className: 'route-group-count', text: String(groupRoutes.length) }),
    );
    if (groupWarned) header.append(element('span', { className: 'route-group-warn', text: `${groupWarned}!` }));
    section.append(header);

    if (!isCollapsed) {
      const list = element('div', { className: 'route-group-items' });
      for (const route of groupRoutes) {
        const health = indexes.healthByTarget.get(route.target) || emptyHealth();
        const fallbacks = (config?.fallbacks?.[route.target] || []).length;
        const inflight = activeCounts.get(route.name) || 0;
        if (inflight > 0) renderedInflight.set(route.name, inflight);
        const item = button('', {
          className: `route-item${route.name === state.selected ? ' active' : ''}${health.enabled ? '' : ' is-disabled'}`,
          'data-select-route': route.name,
        });
        const topRow = element('div', { className: 'route-top' });
        const nameWrap = element('span', { className: 'route-name-wrap' }, [
          element('span', { className: `route-blip ${health.tone}`, 'aria-hidden': 'true' }),
          element('span', { className: 'route-name', text: route.name }),
        ]);
        const pills = element('span', { className: 'route-item-pills' });
        if (inflight > 0) pills.append(element('span', { className: 'route-inflight', text: `${inflight} live` }));
        if (route.kind === 'alias') pills.append(element('span', { className: 'route-tag alias', text: 'alias' }));
        else if (!health.enabled) pills.append(element('span', { className: 'route-tag off', text: 'off' }));
        else if (health.mode && health.mode !== 'chat') pills.append(element('span', { className: 'route-tag mode', text: health.mode }));
        topRow.append(nameWrap, pills);

        const summary = route.kind === 'alias'
          ? `→ ${route.target}`
          : `${health.healthy}/${health.deployments.length} ready${fallbacks ? ` · ${fallbacks} fallback${fallbacks === 1 ? '' : 's'}` : ''}`;
        item.append(topRow, element('div', { className: 'route-meta' }, [
          element('span', { text: summary }),
          health.warned ? element('span', { className: 'route-warn-note', text: `${health.warned} alert` }) : null,
        ]));
        list.append(item);
      }
      section.append(list);
    }
    container.append(section);
  }
}

function updateRouteListLiveCounts() {
  const next = activeCountByRoute();
  let changed = next.size !== renderedInflight.size;
  if (!changed) {
    for (const [name, count] of next) {
      if (renderedInflight.get(name) !== count) { changed = true; break; }
    }
  }
  if (!changed) return;
  const list = byId('routeList');
  if (!list) return;
  const touched = new Set([...renderedInflight.keys(), ...next.keys()]);
  for (const name of touched) {
    const count = next.get(name) || 0;
    if ((renderedInflight.get(name) || 0) === count) continue;
    const escaped = typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
      ? CSS.escape(name) : name.replace(/["\\]/g, '\\$&');
    const item = list.querySelector(`[data-select-route="${escaped}"]`);
    const pills = item?.querySelector('.route-item-pills');
    if (!pills) continue;
    let badge = pills.querySelector('.route-inflight');
    if (count > 0) {
      if (!badge) {
        badge = element('span', { className: 'route-inflight' });
        pills.prepend(badge);
      }
      badge.textContent = `${count} live`;
    } else if (badge) {
      badge.remove();
    }
  }
  renderedInflight = next;
}

export function renderMetrics() {
  byId('metricActive').textContent = state.metrics.active.toLocaleString();
  byId('metricSuccess').textContent = state.metrics.success.toLocaleString();
  byId('metricErrors').textContent = state.metrics.errors.toLocaleString();
  byId('metricFailovers').textContent = state.metrics.failovers.toLocaleString();
  byId('metricLag').textContent = formatLatency(state.metrics.lag);
  byId('pauseButton').setAttribute('aria-pressed', String(state.paused));
  byId('pauseButton').title = state.paused ? 'Resume live stream' : 'Pause live stream';
  byId('pauseButton').setAttribute('aria-label', state.paused ? 'Resume live stream' : 'Pause live stream');
  byId('replayButton').disabled = !state.events.length || state.replaying;

  const inletCount = byId('inletActiveCount');
  if (inletCount) {
    const route = selectedRoute();
    let count = 0;
    if (route) {
      for (const req of state.activeRequests.values()) {
        if (req.model === route.name || req.model === route.target || req.group === route.target) count++;
      }
    }
    inletCount.hidden = count === 0;
    inletCount.textContent = count ? `${count} active` : '';
  }
}

export function renderDraftBar() {
  const bar = byId('draftBar');
  if (!bar) return;
  const status = byId('saveState');
  const message = byId('draftMessage');
  bar.dataset.status = state.saveStatus;
  if (state.saveStatus === 'saving') status.textContent = 'Saving';
  else if (state.saveStatus === 'conflict') status.textContent = 'Syncing';
  else if (state.saveStatus === 'error') status.textContent = 'Save failed';
  else status.textContent = 'Live';
  message.textContent = state.saveMessage || '';
  bar.title = state.saveMessage || 'All routing changes are live.';
}

export function renderLive() {
  renderMetrics();
  updateRouteListLiveCounts();
  renderEvents();
  if (state.selectedEvent !== null && !state.eventSequences.has(state.selectedEvent)) {
    renderInspector();
  }
}

export function renderAll() {
  renderSetupStrip();
  renderRouteList();
  renderMetrics();
  renderDraftBar();
  renderRouteHeader();
  renderArena();
  renderEvents();
  renderInspector();
}
