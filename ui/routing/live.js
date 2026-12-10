import { notice, setConnection } from './dom.js';
import { subscribeLiveState } from '../shared/live-state.js';
import { state, appendEvent, emit } from './store.js';

const EVENT_TYPES = [
  'request_started',
  'route_plan',
  'attempt_skipped',
  'attempt_started',
  'attempt_finished',
  'failover',
  'request_finished',
];
const SUCCESS_STATUSES = new Set(['success', 'succeeded', 'ok', 'completed']);
const REQUEST_LIMIT = 2000;
const REQUEST_TRIM_TARGET = 1500;
let unsubscribe = null;

function timestamp(value) {
  if (value === undefined || value === null) return Date.now();
  if (typeof value === 'number') return value < 10_000_000_000 ? value * 1000 : value;
  const numeric = Number(value);
  if (Number.isFinite(numeric) && String(value).trim() !== '') return numeric < 10_000_000_000 ? numeric * 1000 : numeric;
  const parsed = Date.parse(value);
  return Number.isFinite(parsed) ? parsed : Date.now();
}

function stringValue(value) {
  if (value === undefined || value === null) return null;
  if (typeof value === 'string' || typeof value === 'number') return String(value);
  return null;
}

function optionalNumber(value) {
  const parsed = Number(value);
  return Number.isFinite(parsed) ? parsed : null;
}

function terminalOutcome(raw) {
  const status = String(raw.status ?? '').toLocaleLowerCase();
  const numeric = optionalNumber(raw.status);
  if (SUCCESS_STATUSES.has(status) || (numeric !== null && numeric >= 200 && numeric < 400)) return 'success';
  return 'error';
}

function outcomeFor(type, raw) {
  if (type === 'request_started') return 'active';
  if (type === 'request_finished') return terminalOutcome(raw);
  if (type === 'failover') return 'failover';
  if (type === 'attempt_skipped') return 'warning';
  if (type === 'attempt_finished') {
    const status = String(raw.status ?? '').toLocaleLowerCase();
    const numeric = optionalNumber(raw.status);
    return SUCCESS_STATUSES.has(status) || raw.reason === 'upstream_success'
      || (numeric !== null && numeric >= 200 && numeric < 400)
      ? 'attempt_success' : 'attempt_error';
  }
  return 'progress';
}

export function normalizeEvent(raw, fallbackSequence = 0) {
  const sequence = Number(raw.id ?? raw.sequence ?? fallbackSequence);
  const type = String(raw.type ?? 'event').toLocaleLowerCase();
  return {
    sequence: Number.isFinite(sequence) ? sequence : fallbackSequence,
    requestId: stringValue(raw.request_id) || `sequence-${sequence}`,
    kind: type,
    outcome: outcomeFor(type, raw),
    at: timestamp(raw.at_ms),
    group: stringValue(raw.group) || stringValue(raw.model),
    model: stringValue(raw.model),
    endpoint: stringValue(raw.endpoint),
    deploymentId: stringValue(raw.deployment_id),
    providerId: stringValue(raw.provider_id),
    upstreamModel: stringValue(raw.upstream_model),
    attempt: optionalNumber(raw.attempt),
    failoverDepth: optionalNumber(raw.failover_depth),
    candidateCount: optionalNumber(raw.candidate_count),
    reason: stringValue(raw.reason),
    latencyMs: optionalNumber(raw.latency_ms),
    httpStatus: optionalNumber(raw.status),
    status: stringValue(raw.status),
    raw,
  };
}

function updateMetrics(event) {
  const previous = state.requests.get(event.requestId);
  if (event.outcome === 'active' && !previous) {
    state.requests.set(event.requestId, 'active');
    state.activeRequests.set(event.requestId, { model: event.model, group: event.group });
    state.metrics.active += 1;
  }
  if (event.outcome === 'failover') state.metrics.failovers += 1;
  if (event.outcome === 'success' && previous !== 'success' && previous !== 'error') {
    state.metrics.success += 1;
    if (previous === 'active') state.metrics.active = Math.max(0, state.metrics.active - 1);
    state.requests.set(event.requestId, 'success');
    state.activeRequests.delete(event.requestId);
  }
  if (event.outcome === 'error' && previous !== 'success' && previous !== 'error') {
    state.metrics.errors += 1;
    if (previous === 'active') state.metrics.active = Math.max(0, state.metrics.active - 1);
    state.requests.set(event.requestId, 'error');
    state.activeRequests.delete(event.requestId);
  }
  if (state.requests.size > REQUEST_LIMIT) {
    for (const [requestId, status] of state.requests) {
      if (status !== 'active') state.requests.delete(requestId);
      if (state.requests.size <= REQUEST_TRIM_TARGET) break;
    }
  }
  while (state.requests.size > REQUEST_LIMIT) {
    const oldest = state.requests.entries().next().value;
    if (!oldest) break;
    const [requestId, status] = oldest;
    state.requests.delete(requestId);
    if (status === 'active') {
      state.activeRequests.delete(requestId);
      state.metrics.active = Math.max(0, state.metrics.active - 1);
    }
  }
  state.metrics.lag = Math.max(0, Date.now() - event.at);
}

function processEvent(event, animate = true) {
  appendEvent(event);
  updateMetrics(event);
  emit('live-update', { event });
  if (animate) emit('live-event', { event });
}

async function drainQueued() {
  while (!state.paused && state.queuedEvents.length) {
    const queued = state.queuedEvents.shift();
    processEvent(queued.event, queued.animate);
    await new Promise(resolve => setTimeout(resolve, Math.max(18, 90 / state.speed)));
  }
}

export function setPaused(paused) {
  state.paused = paused;
  emit('live-update');
  if (!paused) drainQueued();
}

function acceptEvent(event, animate = true) {
  if (state.eventSequences.has(event.sequence)) return;
  state.eventSequences.add(event.sequence);
  state.nextSequence = Math.max(state.nextSequence, Number(event.sequence) + 1 || 0);
  if (state.paused) {
    state.queuedEvents.push({ event, animate });
    if (state.queuedEvents.length > 500) {
      const dropped = state.queuedEvents.shift();
      if (dropped) state.eventSequences.delete(dropped.event.sequence);
      notice('Paused event buffer reached its limit; the oldest event was dropped.');
    }
    return;
  }
  processEvent(event, animate);
}

export function startLiveEvents() {
  if (unsubscribe) return;
  unsubscribe = subscribeLiveState(raw => {
    if (raw.type === 'stream_resync') {
      state.connected = true;
      state.streamErrors = 0;
      setConnection('live', `Live · ${Math.round(state.quarantineSeconds / 60)}m quarantine`);
      emit('refresh-requested');
      document.dispatchEvent(new CustomEvent('mantice:stream-resync'));
    } else if (raw.type === 'stream_error') {
      state.streamErrors += 1;
      setConnection('error', `Telemetry reconnect ${state.streamErrors}`);
      if (raw.message) notice(raw.message);
    } else if (raw.type === 'routing_changed') {
      emit('refresh-requested');
    } else if (raw.type === 'circuits_changed') {
      emit('circuits-changed');
    } else if (raw.type === 'oauth_changed') {
      emit('refresh-requested');
      document.dispatchEvent(new CustomEvent('mantice:oauth-changed', {
        detail: { providerId: raw.provider_id },
      }));
    } else if (EVENT_TYPES.includes(raw.type)) {
      const normalized = normalizeEvent(raw, state.nextSequence);
      acceptEvent(normalized, Date.now() - normalized.at <= 3000);
    }
  });
}

export function stopLiveEvents() {
  unsubscribe?.();
  unsubscribe = null;
}
