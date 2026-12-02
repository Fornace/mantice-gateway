import { button, byId, element, formatLatency, renderInto } from './dom.js';
import {
  state, currentConfig, groupDeployments, deploymentHealth, selectedRoute,
} from './store.js';
import { renderSetupStrip } from './setup-strip.js';
import { renderRouteHeader } from './route-header.js';
import { renderArena } from './render-arena.js';
import { renderEvents, renderInspector } from './render-events.js';

export { renderRouteHeader };

function routeHealth(route) {
  const config = currentConfig();
  const group = config?.model_groups?.find(item => item.name === route.target);
  const deployments = groupDeployments(route.target, config);
  const healthy = deployments.filter(deployment => deploymentHealth(deployment).eligible).length;
  const warned = deployments.filter(deployment => deploymentHealth(deployment).tone === 'warn').length;
  const enabled = group?.enabled !== false;
  return {
    deployments,
    healthy,
    warned,
    enabled,
    tone: !enabled ? 'quiet' : warned ? 'warn' : healthy ? 'good' : 'quiet',
  };
}

function routeMode(route) {
  const config = currentConfig();
  const group = config?.model_groups?.find(item => item.name === route.target);
  return group?.mode || 'chat';
}

function activeCountByRoute() {
  const counts = new Map();
  for (const req of state.requests.values()) {
    const key = req.model || req.group;
    if (!key) continue;
    counts.set(key, (counts.get(key) || 0) + 1);
  }
  return counts;
}

function routeMatchesQuery(route, query, config) {
  if (!query) return true;
  if (route.name.toLocaleLowerCase().includes(query)) return true;
  if (route.target.toLocaleLowerCase().includes(query)) return true;
  const aliases = Object.entries(config?.aliases || {})
    .filter(([, target]) => target === route.target)
    .map(([alias]) => alias);
  if (aliases.some(alias => alias.toLocaleLowerCase().includes(query))) return true;
  const deps = groupDeployments(route.target, config);
  return deps.some(d =>
    String(d.upstream_model || '').toLocaleLowerCase().includes(query)
    || String(d.provider_id || '').toLocaleLowerCase().includes(query));
}

export function renderRouteList() {
  renderInto(byId('routeList'), buildRouteList);
}

function buildRouteList(container) {
  const config = currentConfig();
  const query = byId('routeSearch')?.value.trim().toLocaleLowerCase() || '';
  const filter = state.routeFilter || 'all';
  const collapsed = state.collapsedRouteGroups || new Set();
  const activeCounts = activeCountByRoute();

  const totalBadge = byId('routeTotalCount');
  if (totalBadge) totalBadge.textContent = String(state.routes.length);

  let chatCount = 0;
  let mediaCount = 0;
  let alertCount = 0;
  let disabledCount = 0;
  for (const r of state.routes) {
    const mode = routeMode(r);
    if (mode === 'chat' || mode === 'hybrid') chatCount++;
    else mediaCount++;
    const h = routeHealth(r);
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
    if (!routeMatchesQuery(route, query, config)) return false;
    if (filter === 'chat') {
      const m = routeMode(route);
      if (m !== 'chat' && m !== 'hybrid') return false;
    } else if (filter === 'media') {
      const m = routeMode(route);
      if (m === 'chat' || m === 'hybrid') return false;
    } else if (filter === 'alerts') {
      if (routeHealth(route).warned === 0) return false;
    } else if (filter === 'disabled') {
      if (routeHealth(route).enabled) return false;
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
      const deps = groupDeployments(route.target, config);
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
    const groupWarned = groupRoutes.filter(r => routeHealth(r).warned > 0).length;

    const section = element('div', { className: `route-group-section${isCollapsed ? ' collapsed' : ''}` });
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
        const health = routeHealth(route);
        const mode = routeMode(route);
        const fallbacks = (config?.fallbacks?.[route.target] || []).length;
        const inflight = activeCounts.get(route.name) || (route.kind === 'group' ? activeCounts.get(route.target) || 0 : 0);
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
        else if (mode && mode !== 'chat') pills.append(element('span', { className: 'route-tag mode', text: mode }));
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
      for (const req of state.requests.values()) {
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
  renderRouteList();
  renderEvents();
  renderInspector();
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
