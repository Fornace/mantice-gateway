import { button, byId, element, renderInto } from './dom.js';
import { iconSvg } from '../shared/icons.js';
import { state, currentConfig, groupDeployments, selectedRoute, selectedGroup } from './store.js';

function renderAliasBar(route, config) {
  const bar = byId('routeAliasBar');
  if (!bar) return;
  if (!route) {
    bar.hidden = true;
    return;
  }
  if (route.kind === 'alias') {
    bar.hidden = false;
    renderInto(bar, container => {
      container.append(element('span', { className: 'alias-bar-label', text: 'Points to' }));
      container.append(button(route.target, {
        className: 'alias-chip target-jump',
        'data-select-route': route.target,
        title: `Jump to ${route.target}`,
      }));
      container.append(button('Retarget', {
        className: 'button mini-btn',
        'data-retarget-alias': route.name,
      }));
    });
    return;
  }
  const aliases = Object.entries(config?.aliases || {})
    .filter(([, target]) => target === route.name)
    .map(([alias]) => alias)
    .sort((a, b) => a.localeCompare(b));
  bar.hidden = false;
  renderInto(bar, container => {
    container.append(element('span', { className: 'alias-bar-label', text: 'Aliases' }));
    if (!aliases.length) {
      container.append(element('span', { className: 'alias-empty', text: 'None' }));
    } else {
      for (const alias of aliases) {
        const chip = element('span', { className: 'alias-chip' });
        chip.append(element('span', { className: 'alias-chip-name', text: alias }));
        const editBtn = button('', {
          className: 'alias-chip-btn',
          'data-retarget-alias': alias,
          title: `Retarget ${alias}`,
          'aria-label': `Retarget ${alias}`,
        });
        editBtn.innerHTML = iconSvg('pencil');
        const delBtn = button('', {
          className: 'alias-chip-btn danger',
          'data-remove-alias': alias,
          title: `Delete alias ${alias}`,
          'aria-label': `Delete alias ${alias}`,
        });
        delBtn.innerHTML = iconSvg('x');
        chip.append(editBtn, delBtn);
        container.append(chip);
      }
    }
    container.append(button('+ Alias', {
      className: 'alias-add-btn',
      'data-add-alias-for': route.name,
      disabled: state.recovering,
    }));
  });
}

export function renderRouteHeader() {
  const route = selectedRoute();
  const group = selectedGroup();
  const config = currentConfig();
  byId('arenaTitle').textContent = route?.name || 'Select a route';

  const badges = byId('arenaBadges');
  if (badges) {
    renderInto(badges, container => {
      if (!route) return;
      if (route.kind === 'alias') container.append(element('span', { className: 'head-badge alias', text: 'alias' }));
      if (group?.mode) container.append(element('span', { className: 'head-badge mode', text: group.mode }));
      if (group?.public) container.append(element('span', { className: 'head-badge public', text: 'public' }));
      if (group && group.enabled === false) container.append(element('span', { className: 'head-badge off', text: 'disabled' }));
    });
  }

  const deployments = route ? groupDeployments(route.target, config) : [];
  const fallbacks = route ? (config?.fallbacks?.[route.target] || []) : [];
  byId('routeResolution').textContent = route
    ? (route.kind === 'alias'
      ? `Alias resolving to ${route.target} · ${deployments.length} primary destination${deployments.length === 1 ? '' : 's'}${fallbacks.length ? ` · ${fallbacks.length} fallback${fallbacks.length === 1 ? '' : 's'}` : ''}`
      : `${deployments.length} primary destination${deployments.length === 1 ? '' : 's'}${fallbacks.length ? ` · ${fallbacks.length} fallback stage${fallbacks.length === 1 ? '' : 's'}` : ' · No fallbacks'}`)
    : 'Pick a route from the left column to manage its execution chain and node settings.';

  renderAliasBar(route, config);

  byId('addDeploymentButton').hidden = !route;
  byId('addDeploymentButton').disabled = !route || state.recovering;

  const editBtn = byId('editRouteButton');
  if (editBtn) {
    editBtn.hidden = !route;
    editBtn.disabled = !route || state.recovering;
  }
  const delBtn = byId('deleteRouteButton');
  if (delBtn) {
    delBtn.hidden = !route;
    delBtn.disabled = !route || state.recovering;
  }
  const pingBtn = byId('pingRouteButton');
  if (pingBtn) {
    const mode = group?.mode || 'chat';
    const canPing = Boolean(route && (mode === 'chat' || mode === 'hybrid') && group?.enabled !== false && deployments.length > 0);
    pingBtn.hidden = !route || (mode !== 'chat' && mode !== 'hybrid');
    pingBtn.disabled = !canPing || state.recovering;
  }

  const toggleWrap = byId('routeEnabledToggle');
  if (toggleWrap) {
    toggleWrap.hidden = !group;
    if (group) {
      byId('routeEnabled').checked = Boolean(group?.enabled);
      byId('routeEnabled').disabled = state.recovering;
    }
  }

  const statsUrl = new URL('/statistics', location.origin);
  if (route) statsUrl.searchParams.set('route', route.target);
  byId('statsLink').href = statsUrl.pathname + statsUrl.search;
}
