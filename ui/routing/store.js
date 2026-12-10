import { validateRoutingDraft } from './validation.js';

const EVENT_LIMIT = 500;

export const state = {
  routing: null,
  draft: null,
  providers: new Map(),
  circuits: [],
  discovery: [],
  modelCards: new Map(),
  deploymentStats: new Map(),
  routeSuggestions: new Map(),
  circuitLoadedAt: 0,
  quarantineSeconds: 1200,
  routes: [],
  selected: null,
  selectedEvent: null,
  selectedDeployment: null,
  dirty: false,
  saving: false,
  recovering: false,
  saveStatus: 'saved',
  saveMessage: 'All routing changes are live.',
  connected: false,
  paused: false,
  replaying: false,
  speed: 1,
  nextSequence: 0,
  events: [],
  eventSequences: new Set(),
  queuedEvents: [],
  requests: new Map(),
  activeRequests: new Map(),
  streamErrors: 0,
  metrics: { active: 0, success: 0, errors: 0, failovers: 0, lag: null },
};

export function emit(name, detail = {}) {
  document.dispatchEvent(new CustomEvent(`mantice:${name}`, { detail }));
}

export function cloneRouting(source = state.routing) {
  return source ? structuredClone(source) : null;
}

export function currentConfig() {
  return state.draft || state.routing;
}

export function resolveAlias(name, config = currentConfig()) {
  const seen = new Set();
  let target = name;
  while (config?.aliases?.[target] && !seen.has(target)) {
    seen.add(target);
    target = config.aliases[target];
  }
  return target;
}

export function rebuildRoutes() {
  const config = state.routing;
  if (!config) return;
  // This is the admin list. Public controls the client catalog, not editing.
  const groupNames = new Set((config.model_groups || [])
    .filter(group => !group.name.endsWith('/*'))
    .map(group => group.name));
  const aliases = Object.entries(config.aliases || {})
    .filter(([, target]) => groupNames.has(target))
    .map(([name, target]) => ({ name, target, kind: 'alias' }));
  const groups = [...groupNames]
    .map(name => ({ name, target: name, kind: 'model' }));
  state.routes = [...aliases, ...groups].sort((left, right) => left.name.localeCompare(right.name));
}

export function selectedRoute() {
  return state.routes.find(route => route.name === state.selected) || null;
}

export function selectedGroup(config = currentConfig()) {
  const route = selectedRoute();
  return route
    ? config?.model_groups?.find(group => group.name === route.target) || null
    : null;
}

export function routeAutoOptimize(config = currentConfig()) {
  return Boolean(selectedGroup(config)?.auto_optimize);
}

let providersIndexRef = null;
let providersById = new Map();
let circuitsIndexRef = null;
let circuitsByDeployment = new Map();
let circuitsByProviderModel = new Map();

function providerIndex(providers) {
  if (providersIndexRef === providers) return providersById;
  providersIndexRef = providers;
  providersById = new Map();
  for (const p of providers || []) providersById.set(p.id, p);
  return providersById;
}

function circuitIndexes() {
  if (circuitsIndexRef === state.circuits) return;
  circuitsIndexRef = state.circuits;
  circuitsByDeployment = new Map();
  circuitsByProviderModel = new Map();
  for (const circuit of state.circuits) {
    for (const id of circuit.deployment_ids || []) {
      if (!circuitsByDeployment.has(id)) circuitsByDeployment.set(id, circuit);
    }
    const key = `${circuit.provider_id}\0${circuit.upstream_model}`;
    if (!circuitsByProviderModel.has(key)) circuitsByProviderModel.set(key, circuit);
  }
}

export function groupDeployments(group, config = currentConfig()) {
  return (config?.deployments || []).filter(deployment => deployment.model_group === group);
}

export function getRouteProviderGroup(route, routingConfig = state.routing, providersMap = state.providers) {
  const deployments = (routingConfig?.deployments || []).filter(item => item.model_group === route.target);
  if (deployments.length > 0) {
    const provId = deployments[0].provider_id;
    const provider = providersMap.get(provId);
    if (provider) {
      return provider.name || provider.id;
    }
    if (provId) {
      return provId;
    }
  }
  const lowerName = route.name.toLowerCase();
  const lowerTarget = route.target.toLowerCase();
  if (lowerName.includes('gpt') || lowerName.includes('openai') || lowerTarget.includes('gpt') || lowerTarget.includes('openai')) {
    return 'OpenAI';
  }
  if (lowerName.includes('claude') || lowerName.includes('anthropic') || lowerTarget.includes('claude') || lowerTarget.includes('anthropic')) {
    return 'Anthropic';
  }
  if (lowerName.includes('gemini') || lowerName.includes('google') || lowerTarget.includes('gemini') || lowerTarget.includes('google')) {
    return 'Google';
  }
  if (lowerName.includes('grok') || lowerName.includes('xai') || lowerTarget.includes('grok') || lowerTarget.includes('xai')) {
    return 'xAI';
  }
  if (route.kind === 'alias') {
    return 'Alias Groups';
  }
  return 'Other';
}

export const formatPricePerMillion = value => {
  const price = Number(value) * 1_000_000;
  if (!Number.isFinite(price)) return '—';
  return price === 0 ? 'plan' : `$${price.toLocaleString(undefined, { maximumFractionDigits: 4 })}`;
};

export function modelFacts(deployment, cardEntry, rangeEntry) {
  const card = cardEntry?.card || {};
  const reasoning = cardEntry?.configured_reasoning || {};
  const requests = Number(rangeEntry?.requests || 0);
  const successes = Number(rangeEntry?.successes || 0);
  return {
    inputPrice: formatPricePerMillion(deployment.input_cost_per_token),
    outputPrice: formatPricePerMillion(deployment.output_cost_per_token),
    context: Number(card.limits?.max_input_tokens || 0),
    maxOutput: Number(card.limits?.max_output_tokens || 0),
    reasoningEnabled: reasoning.enabled,
    reasoningEffort: reasoning.effort,
    reasoningMode: card.reasoning?.mode || 'unknown',
    averageLatencyMs: Number(rangeEntry?.average_latency_ms || 0),
    outputTokensPerSecond: Number(rangeEntry?.output_tokens_per_second || 0),
    requests,
    successRate: requests ? successes / requests : null,
  };
}

export function providerFor(deployment) {
  const configured = providerIndex(currentConfig()?.providers).get(deployment.provider_id);
  const runtime = state.providers.get(deployment.provider_id);
  if (!configured && !runtime) return null;
  const merged = { ...configured, ...runtime };
  if (configured?.enabled === false || runtime?.enabled === false) {
    merged.enabled = false;
  }
  return merged;
}

export function circuitFor(deployment) {
  circuitIndexes();
  const circuit = circuitsByDeployment.get(deployment.id)
    || circuitsByProviderModel.get(`${deployment.provider_id}\0${deployment.upstream_model}`);
  if (circuit?.state === 'open' && circuitRemaining(circuit) === 0) {
    return { ...circuit, state: 'probe_ready' };
  }
  return circuit;
}

// The wait a card should show, derived from the absolute deadline the provider
// gave, so it ticks locally without a network refresh.
export function resetCountdown(circuit) {
  const diagnosis = circuit?.diagnosis;
  if (!diagnosis || diagnosis.kind === 'entitlement') return null;
  const resetAt = Number(diagnosis.reset_at);
  if (!Number.isFinite(resetAt) || resetAt <= 0) return null;
  const seconds = Math.max(0, Math.round(resetAt - Date.now() / 1000));
  const opened = Number(circuit.updated_at);
  const span = Number.isFinite(opened) && resetAt > opened ? resetAt - opened : 0;
  return {
    seconds,
    inexact: diagnosis.reset_exact === false,
    progress: span > 0 ? Math.min(1, Math.max(0, 1 - seconds / span)) : 0,
    at: resetAt,
  };
}

export function circuitRemaining(circuit) {
  const elapsed = Math.max(0, Math.floor((Date.now() - state.circuitLoadedAt) / 1000));
  return Math.max(0, Number(circuit?.remaining_seconds || 0) - elapsed);
}

const KIND_LABEL = {
  quota_exhausted: 'Out of quota',
  entitlement: 'Not entitled',
  authentication: 'Bad credential',
  rate_limited: 'Rate limited',
  server_error: 'Upstream down',
  transport: 'Unreachable',
  bad_request: 'Rejected',
};

// A circuit exists only while the route has not answered since it failed, so a
// live circuit always describes the route's current standing, whatever its
// probe state. `eligible` is the separate question of whether the next request
// may try it again: a probe-ready route is eligible and still broken.
export function deploymentHealth(deployment) {
  const provider = providerFor(deployment);
  if (!deployment.enabled) {
    return { tone: 'quiet', label: 'Disabled', circuit: null, eligible: false };
  }
  if (!provider) {
    return { tone: 'quiet', label: 'Missing provider', circuit: null, eligible: false };
  }
  if (!provider.enabled) {
    return { tone: 'quiet', label: 'Provider disabled', circuit: null, eligible: false };
  }
  const circuit = circuitFor(deployment);
  if (circuit) {
    const label = KIND_LABEL[circuit.diagnosis?.kind]
      || (circuit.state === 'open' ? 'Quarantined' : 'Probing');
    return {
      tone: 'warn',
      label,
      circuit,
      eligible: circuit.state === 'probe_ready',
    };
  }
  if (provider.failures > provider.successes && provider.failures > 0) {
    return { tone: 'warn', label: 'Recent failures', circuit: null, eligible: true };
  }
  return { tone: 'good', label: 'Available', circuit: null, eligible: true };
}

export function resetCreditsFor(providerId) {
  return (globalThis.MANTICE_PLUGINS || []).map(plugin => plugin.resetCreditsFor?.(providerId)).find(Boolean);
}

export function applyEnrichment({ discovery, modelCards, rangeStats } = {}) {
  if (discovery !== undefined && discovery !== null) state.discovery = discovery.data || [];
  if (modelCards !== undefined && modelCards !== null) {
    state.modelCards = new Map((modelCards.data || []).map(row => [row.deployment_id, row]));
  }
  if (rangeStats !== undefined && rangeStats !== null) {
    state.deploymentStats = new Map(Object.entries(rangeStats.deployment_stats || {}));
  }
}

export function applySnapshot(routing, providers, circuits, discovery, modelCards, rangeStats) {
  state.routing = routing;
  state.draft = cloneRouting(routing);
  state.providers = new Map((providers?.data || []).map(provider => [provider.id, provider]));
  state.circuits = circuits?.data || [];
  state.circuitLoadedAt = Date.now();
  state.quarantineSeconds = Number(circuits?.configured_ttl_seconds || 1200);
  if (discovery !== undefined) state.discovery = discovery?.data || [];
  if (modelCards !== undefined) state.modelCards = new Map((modelCards?.data || []).map(row => [row.deployment_id, row]));
  if (rangeStats !== undefined) state.deploymentStats = new Map(Object.entries(rangeStats?.deployment_stats || {}));
  state.routeSuggestions = new Map();
  state.dirty = false;
  state.saving = false;
  state.recovering = false;
  state.saveStatus = 'saved';
  state.saveMessage = 'All routing changes are live.';
  rebuildRoutes();
}

export function restoreRoutingSnapshot(routing) {
  state.routing = routing;
  state.draft = cloneRouting(routing);
  state.dirty = false;
  rebuildRoutes();
}

export function chooseInitialRoute(preferred = null) {
  const parameters = new URLSearchParams(location.search);
  const requested = parameters.get('route');
  const provider = parameters.get('provider');
  const deployment = parameters.get('deployment');
  let route = requested ? state.routes.find(item => item.name === requested) : null;
  if (!route && requested) route = state.routes.find(item => item.target === requested);
  if (!route && provider) {
    route = state.routes.find(item => groupDeployments(item.target, state.routing)
      .some(candidate => candidate.provider_id === provider));
  }
  state.selected = route?.name || preferred
    || state.routes.find(item => item.name === state.selected)?.name
    || state.routes[0]?.name || null;
  state.selectedDeployment ||= deployment || null;
}

export function setSelectedRoute(name) {
  if (!state.routes.some(route => route.name === name)) return;
  state.selected = name;
  state.selectedDeployment = null;
  const url = new URL(location.href);
  url.searchParams.set('route', name);
  url.searchParams.delete('provider');
  url.searchParams.delete('deployment');
  history.replaceState(null, '', url.pathname + url.search);
  emit('render');
}

export function markDirty() {
  state.dirty = true;
  state.saveStatus = 'saving';
  state.saveMessage = 'Publishing the latest routing change…';
  emit('render');
  emit('save-requested');
}

export function createCoalescingSaveQueue(worker) {
  let active = false;
  let pending = false;
  let waiters = [];

  function settle() {
    if (active || pending) return;
    const ready = waiters;
    waiters = [];
    ready.forEach(resolve => resolve());
  }

  async function drain() {
    if (active) return;
    active = true;
    try {
      while (pending) {
        pending = false;
        if (await worker() === false) {
          pending = false;
          break;
        }
      }
    } finally {
      active = false;
      settle();
    }
  }

  return {
    request() {
      pending = true;
      void drain();
    },
    enqueue() {
      this.request();
      return this.whenIdle();
    },
    hasPending: () => pending,
    whenIdle() {
      if (!active && !pending) return Promise.resolve();
      return new Promise(resolve => waiters.push(resolve));
    },
  };
}

export function validateDraft() {
  return validateRoutingDraft(state.draft, state.routing);
}

export function appendEvent(event) {
  state.events.push(event);
  if (state.events.length > EVENT_LIMIT) {
    const removed = state.events.splice(0, state.events.length - EVENT_LIMIT);
    for (const item of removed) state.eventSequences.delete(item.sequence);
  }
}
