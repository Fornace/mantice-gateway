import { byId } from './dom.js';
import { executionGroupNames } from './execution-chain.js';
import { state, currentConfig, selectedRoute } from './store.js';

const routeSignals = new Map();
const MAX_ROUTE_SIGNALS = 80;

const SIGNALS = {
  active: {
    color: 'rgb(56 189 248)',
    glow: 'rgb(56 189 248 / 26%)',
    duration: 560,
  },
  success: {
    color: 'rgb(34 197 94)',
    glow: 'rgb(34 197 94 / 24%)',
    duration: 780,
  },
  failure: {
    color: 'rgb(239 68 68)',
    glow: 'rgb(239 68 68 / 30%)',
    duration: 920,
  },
};

function attrValue(value) {
  return typeof CSS !== 'undefined' && typeof CSS.escape === 'function'
    ? CSS.escape(String(value))
    : String(value).replace(/["\\]/g, '\\$&');
}

function deploymentNode(id) {
  if (!id) return null;
  return document.querySelector(`[data-deployment-card="${attrValue(id)}"]`);
}

function groupNode(group) {
  if (!group) return null;
  return document.querySelector(`[data-execution-group="${attrValue(group)}"]`);
}

function routeSelectorNode(group) {
  if (!group) return null;
  const route = state.routes.find(item => item.name === group)
    || state.routes.find(item => item.target === group);
  if (!route) return null;
  return document.querySelector(`[data-select-route="${attrValue(route.name)}"]`);
}

function relevantGroups() {
  const route = selectedRoute();
  if (!route) return new Set();
  const groups = executionGroupNames(route.target, currentConfig());
  groups.add(route.name);
  return groups;
}

function eventTargetsSelectedRoute(event, route) {
  if (event.model) {
    const eventRoute = state.routes.find(item => item.name === event.model);
    if (eventRoute) return eventRoute.target === route.target;
    if (event.model === route.name || event.model === route.target) return true;
  }
  return !event.group || relevantGroups().has(event.group);
}

function reducedMotion() {
  return globalThis.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true;
}

function clearRouteSignal(node) {
  const signal = routeSignals.get(node);
  if (!signal) return;
  clearTimeout(signal.timer);
  signal.animation?.cancel();
  delete node.dataset.routeSignal;
  routeSignals.delete(node);
}

function signalFrames(signal) {
  return [
    { boxShadow: 'inset 0 0 0 1px transparent' },
    {
      borderColor: signal.color,
      boxShadow: `inset 0 0 0 2px ${signal.color}, 0 0 0 3px ${signal.glow}`,
      offset: 0.22,
    },
    { boxShadow: 'inset 0 0 0 1px transparent' },
  ];
}

function signalNode(node, tone) {
  if (!node?.isConnected) return;
  clearRouteSignal(node);
  const signal = SIGNALS[tone];
  node.dataset.routeSignal = tone;
  const animation = !reducedMotion() && typeof node.animate === 'function'
    ? node.animate(signalFrames(signal), {
      duration: signal.duration,
      easing: 'cubic-bezier(.2, .9, .2, 1)',
    })
    : null;
  const record = { animation, timer: 0 };
  record.timer = setTimeout(() => {
    if (routeSignals.get(node) === record) clearRouteSignal(node);
  }, signal.duration + 140);
  routeSignals.set(node, record);
  while (routeSignals.size > MAX_ROUTE_SIGNALS) {
    const oldest = routeSignals.keys().next().value;
    if (!oldest) break;
    clearRouteSignal(oldest);
  }
}

function toneFor(event) {
  if (event.kind === 'request_started' || event.kind === 'attempt_started') return 'active';
  return event.outcome === 'success' || event.outcome === 'attempt_success'
    ? 'success' : 'failure';
}

function signalSelectedRoute(event) {
  const tone = toneFor(event);
  if (event.kind === 'request_started' || event.kind === 'request_finished') {
    signalNode(byId('routeArena'), tone);
    signalNode(byId('arenaInlet'), tone);
  }
  if (event.deploymentId && (event.kind === 'attempt_started' || event.kind === 'attempt_finished')) {
    signalNode(deploymentNode(event.deploymentId), tone);
    return;
  }
  if (event.group && (event.outcome === 'failover' || event.outcome === 'warning')) {
    signalNode(groupNode(event.group), 'failure');
  }
}

function signalRouteSelector(event) {
  if (event.kind !== 'request_started' && event.kind !== 'request_finished') return;
  const key = event.model || event.group;
  if (!key) return;
  signalNode(routeSelectorNode(key), toneFor(event));
}

export function animateEvent(event) {
  const route = selectedRoute();
  signalRouteSelector(event);
  if (route && eventTargetsSelectedRoute(event, route)) signalSelectedRoute(event);
}

function relevantReplayEvents() {
  const groups = relevantGroups();
  if (!groups.size) return [];
  return state.events.filter(event => !event.group || groups.has(event.group)).slice(-80);
}

export async function replayEvents() {
  if (state.replaying) return;
  const events = relevantReplayEvents();
  if (!events.length) return;
  state.replaying = true;
  const wasPaused = state.paused;
  state.paused = true;
  document.dispatchEvent(new CustomEvent('mantice:live-update'));
  let previous = events[0].at;
  for (const event of events) {
    const gap = Math.max(35, Math.min(800, (event.at - previous) / state.speed));
    await new Promise(resolve => setTimeout(resolve, gap));
    animateEvent(event);
    previous = event.at;
  }
  await new Promise(resolve => setTimeout(resolve, 700 / state.speed));
  state.replaying = false;
  state.paused = wasPaused;
  document.dispatchEvent(new CustomEvent('mantice:replay-finished'));
}

export function clearOrbs() {
  for (const node of [...routeSignals.keys()]) clearRouteSignal(node);
}

export function bindOrbs(signal) {
  document.addEventListener('mantice:live-event', event => animateEvent(event.detail.event), { signal });
}
