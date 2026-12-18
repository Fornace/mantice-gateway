import { byId, button, clear, element, renderInto } from './dom.js';
import { iconSvg } from '../shared/icons.js';
import { executionStages } from './execution-chain.js';
import {
  state, currentConfig, selectedRoute, deploymentHealth, providerFor,
  getRouteProviderGroup, routeAutoOptimize,
} from './store.js';
import { suggestionForRoute } from './suggestions.js';
import { healthLabel, healthClock } from './render-chain.js';
import { stageTiers } from './render-tier.js';
import { wrapFilterSelect } from '../shared/filter-select.js';

const QUARANTINE_FALLBACK = 'No upstream reason was recorded.';

function miniButton(label, action, value, description, disabled = false) {
  return button(label, {
    className: 'mini-button',
    [`data-${action}`]: value,
    'aria-label': description,
    title: description,
    disabled,
  });
}

function stageStatus(stage) {
  const active = stage.candidates.filter(candidate => candidate.enabled && providerFor(candidate)?.enabled !== false);
  const eligible = active.filter(candidate => deploymentHealth(candidate).eligible).length;
  const quarantined = active.filter(candidate => Boolean(deploymentHealth(candidate).circuit)).length;
  const disabled = stage.candidates.length - active.length;
  return [
    `${eligible} eligible`,
    `${stage.candidates.length} total`,
    quarantined ? `${quarantined} quarantined` : '',
    disabled ? `${disabled} disabled` : '',
  ].filter(Boolean).join(' · ');
}

function stageMarker(stage) {
  if (stage.directIndex === null) {
    return element('span', { className: 'stage-number', text: stage.number });
  }
  return button(String(stage.number), {
    className: 'stage-number draggable',
    'data-drag-fallback': stage.directIndex,
    'aria-label': `Reorder fallback group ${stage.group}`,
    title: 'Drag to reorder this fallback stage',
    disabled: state.recovering,
  });
}

function stageActions(stage, directChainLength) {
  const actions = element('span', { className: 'stage-actions' });
  if (stage.directIndex === null) return actions;
  actions.append(
    Object.assign(miniButton('', 'move-fallback', `${stage.directIndex}:-1`, 'Move fallback earlier', state.recovering || stage.directIndex === 0), { innerHTML: iconSvg('arrowup') }),
    Object.assign(miniButton('', 'move-fallback', `${stage.directIndex}:1`, 'Move fallback later', state.recovering || stage.directIndex === directChainLength - 1), { innerHTML: iconSvg('arrowdown') }),
    Object.assign(miniButton('', 'delete-fallback', stage.directIndex, 'Remove fallback', state.recovering), { innerHTML: iconSvg('x') }),
  );
  return actions;
}

function stageCopy(stage, totalStages) {
  if (stage.number === 1) {
    if (totalStages === 1) return 'Single stage. Weight splits traffic within a tier.';
    return 'Every eligible candidate here runs before fallback stage 1. Tiers run top to bottom; candidates inside a tier are load-balanced by weight.';
  }
  const prefix = 'Reached only after every eligible candidate above is exhausted.';
  if (stage.number === totalStages) return `${prefix} Terminal stage.`;
  return `${prefix} Runs before fallback stage ${stage.fallbackNumber + 1}.`;
}

function stageHeader(stage, totalStages, directChainLength) {
  const title = stage.number === 1
    ? `Primary · ${stage.group}`
    : `Fallback ${stage.fallbackNumber} · ${stage.group}`;
  const lineage = stage.depth > 1
    ? `Nested from ${stage.source} · depth ${stage.depth}`
    : stage.number > 1 ? `After ${stage.source}` : 'Resolved route target';
  return element('header', { className: 'stage-bar' }, [
    stageMarker(stage),
    element('div', { className: 'stage-id' }, [
      element('h3', { text: title }),
      element('p', { className: 'stage-kicker', text: lineage }),
    ]),
    element('p', { className: 'stage-summary', text: stageStatus(stage) }),
    element('p', { className: 'stage-copy', text: stageCopy(stage, totalStages) }),
    stageActions(stage, directChainLength),
  ]);
}

function executionStage(stage, stages, directChainLength, config) {
  const classes = ['execution-stage', stage.number === 1 ? 'stage-primary' : 'stage-fallback'];
  if (stage.directIndex !== null) classes.push('fallback-item');
  const attributes = {
    className: classes.join(' '),
    'data-render-key': `stage:${stage.source}:${stage.group}:${stage.depth}`,
    'data-execution-stage': stage.number,
    'data-execution-group': stage.group,
  };
  if (stage.number > 1) attributes['data-fallback-stage'] = stage.fallbackNumber;
  if (stage.directIndex !== null) attributes['data-fallback-index'] = stage.directIndex;
  return element('section', attributes, [
    stageHeader(stage, stages.length, directChainLength),
    stageTiers(stage, config, { blocked: state.recovering, stages }),
  ]);
}

function renderRouteControls(route) {
  const controls = byId('routeControls');
  controls.hidden = !route;
  renderInto(controls, output => buildRouteControls(output, route));
}

function buildRouteControls(controls, route) {
  if (!route) return;
  const automatic = routeAutoOptimize();
  const toggle = element('input', {
    // autocomplete off: on reload the browser restores control state and fires
    // change, which would silently publish a routing edit nobody made.
    id: 'autoOptimizeHierarchy', type: 'checkbox', checked: automatic,
    autocomplete: 'off', disabled: state.recovering,
  });
  const mode = element('label', { className: 'route-mode', htmlFor: 'autoOptimizeHierarchy' }, [
    element('span', { className: 'route-mode-copy' }, [
      element('strong', { text: 'Auto optimize' }),
      element('span', { text: automatic ? 'Health can reorder' : 'Manual order' }),
    ]),
    element('span', { className: 'switch-control' }, [
      toggle,
      element('span', { className: 'switch-track', 'aria-hidden': 'true' }),
    ]),
  ]);
  const suggestion = suggestionForRoute(route.target);
  const details = element('details', { className: 'route-insights' });
  const summary = element('summary', {
    text: suggestion ? '1 suggestion' : 'Route insights',
  });
  const body = element('div', { className: 'route-insights-body' });
  if (suggestion) {
    state.routeSuggestions.set(suggestion.id, suggestion);
    const deployment = currentConfig().deployments.find(item => item.id === suggestion.deploymentId);
    body.append(element('article', { className: 'suggestion-card' }, [
      element('div', {}, [
        element('strong', { text: `Move ${deployment?.upstream_model || suggestion.deploymentId} first` }),
        element('span', { text: suggestion.reason }),
      ]),
      button('Apply', {
        className: 'button', 'data-apply-suggestion': suggestion.id,
        disabled: state.recovering,
      }),
    ]));
  } else {
    body.append(element('p', { className: 'empty-copy', text: 'No clear change from 24h data.' }));
  }
  details.append(summary, body);
  controls.append(mode, details);
}

function renderFallbackControls(route) {
  const controls = byId('fallbackRail');
  controls.hidden = false;
  renderInto(controls, output => buildFallbackControls(output, route));
}

function buildFallbackControls(controls, route) {
  const config = currentConfig();
  const chain = config?.fallbacks?.[route.target] || [];
  const select = element('select', { id: 'newFallback', 'aria-label': 'Fallback group to add' });
  select.append(element('option', { value: '', text: 'Choose a group…' }));
  const groups = {};
  for (const group of config.model_groups || []) {
    if (!group.enabled || group.name === route.target || chain.includes(group.name)) continue;
    const groupName = getRouteProviderGroup({ name: group.name, target: group.name, kind: 'model' }, config, state.providers);
    if (!groups[groupName]) groups[groupName] = [];
    groups[groupName].push(group);
  }
  const groupNames = Object.keys(groups).sort((a, b) => {
    if (a === 'Alias Groups') return 1;
    if (b === 'Alias Groups') return -1;
    return a.localeCompare(b);
  });
  for (const groupName of groupNames) {
    const optGroup = element('optgroup', { label: groupName });
    for (const group of groups[groupName].sort((a, b) => a.name.localeCompare(b.name))) {
      optGroup.append(element('option', { value: group.name, text: group.name }));
    }
    select.append(optGroup);
  }
  controls.append(
    element('div', {}, [
      element('h3', { text: 'Extend chain' }),
    ]),
    element('div', { className: 'fallback-add' }, [
      wrapFilterSelect(select, {
        compact: true,
        mono: true,
        placeholder: 'Filter routes...',
        emptyText: 'No matching routes',
      }),
      button('Add', { className: 'button', id: 'addFallback', disabled: state.recovering }),
    ]),
  );
}

export function renderArena() {
  const bumpToggle = byId('autoVersionBump');
  if (bumpToggle) bumpToggle.checked = currentConfig()?.auto_version_bump !== false;
  const route = selectedRoute();
  renderInto(byId('routeLanes'), container => {
    if (!route) {
      container.append(element('p', { className: 'empty-copy', text: 'Select a route to load its execution chain.' }));
      return;
    }
    const config = currentConfig();
    const stages = executionStages(route.target, config);
    const directChainLength = config?.fallbacks?.[route.target]?.length || 0;
    stages.forEach((stage, index) => {
      if (index) container.append(element('div', {
        className: 'stage-handoff',
        'data-render-key': `handoff:${stage.source}:${stage.group}:${stage.depth}`,
        text: `↓ only after stage ${index} · ${stages[index - 1].group} is exhausted`,
      }));
      container.append(executionStage(stage, stages, directChainLength, config));
    });
  });
  renderRouteControls(route);
  if (route) renderFallbackControls(route);
  else clear(byId('fallbackRail')).hidden = true;
}

export function updateCountdowns() {
  const route = selectedRoute();
  const candidates = route ? executionStages(route.target, currentConfig())
    .flatMap(stage => stage.candidates) : [];
  for (const node of document.querySelectorAll('[data-countdown]')) {
    const deployment = candidates.find(item => item.id === node.dataset.countdown);
    const health = deployment ? deploymentHealth(deployment) : null;
    if (!health?.circuit) continue;
    const label = node.querySelector('.state-label');
    if (label) label.textContent = health.label;
    node.setAttribute('aria-label', healthLabel(health));
    const clock = healthClock(health);
    const face = node.querySelector('[data-clock]');
    if (face && clock) {
      face.textContent = clock.text;
      face.className = `state-clock ${clock.kind}`;
      face.title = clock.title;
    }
    const bar = node.querySelector('[data-bar]');
    if (bar && clock) bar.style.width = `${(clock.progress * 100).toFixed(2)}%`;
  }
  for (const node of document.querySelectorAll('[data-quarantine-note]')) {
    const deployment = candidates.find(item => item.id === node.dataset.quarantineNote);
    const circuit = deployment ? deploymentHealth(deployment).circuit : null;
    if (!circuit) continue;
    node.textContent = circuit.diagnosis?.summary || circuit.reason || QUARANTINE_FALLBACK;
  }
  for (const node of document.querySelectorAll('[data-quarantine-raw]')) {
    const deployment = candidates.find(item => item.id === node.dataset.quarantineRaw);
    const circuit = deployment ? deploymentHealth(deployment).circuit : null;
    if (!circuit) continue;
    node.textContent = circuit.reason || QUARANTINE_FALLBACK;
  }
}
