import assert from 'node:assert/strict';
import { FakeNode, installFakeDom, nodes } from './dom-fixture.mjs';

const mounts = installFakeDom(['routeLanes', 'routeControls', 'fallbackRail']);
const { state, applySnapshot, deploymentHealth } = await import('./store.js');
const { renderArena } = await import('./render-arena.js');

function deployment(id, group, priority = 0) {
  return {
    id,
    provider_id: 'provider',
    model_group: group,
    upstream_model: `${id}-model`,
    priority,
    weight: 1,
    enabled: true,
    input_cost_per_token: 0,
    output_cost_per_token: 0,
  };
}

const routing = {
  revision: 'revision',
  providers: [{ id: 'provider', name: 'Provider', enabled: true }],
  model_groups: ['root', 'fallback-a', 'nested', 'fallback-b']
    .map(name => ({ name, public: true, enabled: true })),
  deployments: [
    deployment('root-0', 'root'),
    // root-1 and root-2 share a priority: one parallel tier, split by weight.
    deployment('root-1', 'root', 1),
    deployment('root-2', 'root', 1),
    deployment('fallback-a-0', 'fallback-a'),
    deployment('nested-0', 'nested'),
    deployment('fallback-b-0', 'fallback-b'),
  ],
  aliases: {},
  fallbacks: {
    root: ['fallback-a', 'fallback-b'],
    'fallback-a': ['nested'],
  },
};
const circuits = {
  configured_ttl_seconds: 1200,
  data: [{
    state: 'open',
    provider_id: 'provider',
    upstream_model: 'fallback-a-0-model',
    deployment_ids: ['fallback-a-0'],
    remaining_seconds: 1200,
    reason: 'recorded timeout',
  }],
};

applySnapshot(routing, { data: [] }, circuits, { data: [] }, {
  data: routing.deployments.map(item => ({
    deployment_id: item.id,
    configured_reasoning: { enabled: item.id === 'root-0', effort: 'high' },
    card: {
      limits: { max_input_tokens: 1_000_000, max_output_tokens: 65_536 },
      reasoning: { mode: 'hybrid', efforts: ['low', 'medium', 'high'] },
    },
  })),
}, {
  deployment_stats: { 'root-0': {
    requests: 4, successes: 4, average_latency_ms: 1234, output_tokens_per_second: 42.5,
  } },
});
state.selected = 'root';
// Model facts render on the row you selected, so select one before asserting them.
state.selectedDeployment = 'root-0';
renderArena();

const routeLanes = mounts.get('routeLanes');
const stages = nodes(routeLanes, node => node.attributes['data-execution-group']);
assert.deepEqual(stages.map(stage => stage.dataset.executionGroup), [
  'root', 'fallback-a', 'nested', 'fallback-b',
]);
assert.deepEqual(stages.map(stage =>
  nodes(stage, node => node.attributes['data-deployment-card'])
    .map(card => card.dataset.deploymentCard)), [
  ['root-0', 'root-1', 'root-2'], ['fallback-a-0'], ['nested-0'], ['fallback-b-0'],
]);
assert(nodes(stages[0], node => node.textContent.includes('before fallback stage 1')).length);
assert(nodes(stages[1], node => node.textContent.includes('recorded timeout')).length);
assert.deepEqual(stages.map(stage => stage.attributes['data-fallback-index'] ?? null), [
  null, '0', null, '1',
]);
assert.equal(nodes(routeLanes, node => node.attributes['data-drag-fallback']).length, 2);
assert.equal(nodes(stages[0], node => node.attributes['data-drag-deployment']).length, 3);
assert.equal(nodes(stages[1], node => node.attributes['data-drag-deployment']).length, 1);
assert.equal(nodes(stages[0], node => node.attributes['data-refresh-model']).length, 3,
  'every destination exposes explicit provider model refresh');
assert(nodes(stages[0], node => node.textContent === 'Price').length);
assert(nodes(stages[0], node => node.textContent === 'plan/plan per 1M').length);
assert(nodes(stages[0], node => node.textContent === 'Context').length);
assert(nodes(stages[0], node => node.textContent === '1M').length);
assert(nodes(stages[0], node => node.textContent === 'Reasoning').length);
assert(nodes(stages[0], node => node.textContent === 'high').length);
assert(nodes(stages[0], node => node.textContent === 'Success').length);
assert(nodes(stages[0], node => node.textContent === '100.0%').length);
assert(nodes(stages[0], node => node.textContent === 'Avg latency').length);
assert(nodes(stages[0], node => node.textContent === '1.2 s').length);
assert.equal(mounts.get('fallbackRail').hidden, false);
assert(nodes(mounts.get('fallbackRail'), node => node.textContent === 'Extend chain').length);

// Tiers are labelled by position, so a gappy stored priority never leaks into the UI.
assert.deepEqual(
  nodes(stages[0], node => node.attributes['data-lane-label']).map(node => node.dataset.laneLabel),
  ['P1', 'P2'],
);
// Every tier boundary is an insert point, including before the first and after the last.
assert.equal(nodes(stages[0], node => node.attributes['data-priority-gap']).length, 3);
assert.equal(nodes(stages[0], node => node.attributes['data-insert-tier']).length, 3);
assert.equal(nodes(stages[0], node => node.attributes['data-insert-into']).length, 2);
// A tier holding more than one candidate shows how weight splits its traffic, and
// each card carries the tone of its own segment so the bar reads as their legend.
const bars = nodes(stages[0], node => node.className === 'tier-split');
assert.equal(bars.length, 1, 'only the parallel tier gets a split bar');
const pieces = bars[0].childNodes;
assert.deepEqual(pieces.map(piece => piece.style.width), ['50.00%', '50.00%']);
assert.deepEqual(pieces.map(piece => piece.className), ['split-piece cyan', 'split-piece mint']);
assert.deepEqual(
  pieces.flatMap(piece => piece.childNodes.map(label => label.textContent)),
  ['50%', '50%'],
);
assert.deepEqual(
  nodes(stages[0], node => node.attributes['data-deployment-card'])
    .map(card => card.className.split(' ').find(name => name.startsWith('tone-')) || 'none'),
  ['none', 'tone-cyan', 'tone-mint'],
);
// Quarantined and disabled candidates take no traffic, so they hold no tone.
assert.equal(nodes(stages[1], node => node.className === 'tier-split').length, 0);

// Thinking level is offered per destination when the model card reports reasoning.
const thinking = nodes(stages[0], node => node.attributes['data-think']);
assert.deepEqual(thinking.map(node => node.dataset.think), ['root-0', 'root-1', 'root-2']);
assert.deepEqual(
  thinking[0].childNodes.map(option => option.value),
  ['', 'off', 'low', 'medium', 'high'],
);
// Cross-stage moves remain visible on every row as a precise alternative to drag.
assert.equal(nodes(stages[0], node => node.attributes['data-move-group']).length, 3);

// A probe-ready circuit means the gateway will try the route again, not that
// the route is well. Rendering it as plain "Available" is what let an 18-hour
// quota lockout read as healthy on the routing page for a whole incident.
const nowSeconds = Math.floor(Date.now() / 1000);
const quotaCircuit = {
  state: 'probe_ready',
  provider_id: 'provider',
  upstream_model: 'root-0-model',
  deployment_ids: ['root-0'],
  remaining_seconds: 0,
  reason: '{"error":{"code":429,"status":"RESOURCE_EXHAUSTED"}}',
  diagnosis: {
    kind: 'quota_exhausted',
    summary: 'Out of quota (individual quota) \u00b7 HTTP 429 \u00b7 back at 2026-09-14 09:09 UTC',
    action: 'wait_for_reset',
    retryable: false,
    reset_in_seconds: 66683,
    reset_at: nowSeconds + 66683,
    reset_exact: true,
    reset_source: 'provider_timestamp',
  },
  updated_at: nowSeconds - 3600,
};
state.circuits = [quotaCircuit];
const exhausted = deploymentHealth(routing.deployments.find(item => item.id === 'root-0'));
assert.equal(exhausted.label, 'Out of quota');
assert.equal(exhausted.tone, 'warn');
assert.ok(exhausted.circuit, 'the failure must stay visible while it stands');
// Still eligible: the next request may probe it, so candidate counts are honest.
assert.equal(exhausted.eligible, true);

const { healthLabel, healthClock } = await import('./render-chain.js');
// The countdown must be the provider's reset, never the shorter circuit TTL,
// and it must be derived from the absolute deadline so it ticks every second
// rather than stepping when the 12s circuit poll lands.
const clock = healthClock(exhausted);
assert.equal(clock.kind, 'resumes');
assert.match(clock.text, /^\d+h \d\dm$/);
assert.ok(clock.progress > 0 && clock.progress < 1, 'bar shows elapsed share of the wait');
assert.equal(healthLabel(exhausted), `Out of quota \u00b7 resumes in ${clock.text}`);

// A deadline we inferred from a timezone-less provider stamp is marked "~".
state.circuits = [{ ...quotaCircuit, diagnosis: {
  ...quotaCircuit.diagnosis, reset_exact: false, reset_source: 'assumed_local_time',
} }];
const inferred = deploymentHealth(routing.deployments.find(item => item.id === 'root-0'));
assert.ok(healthClock(inferred).text.startsWith('~'), 'inferred deadlines are marked');

// The clock counts down from the deadline, so two reads a second apart differ.
const later = { ...quotaCircuit, diagnosis: { ...quotaCircuit.diagnosis, reset_at: nowSeconds + 90 } };
state.circuits = [later];
const short = healthClock(deploymentHealth(routing.deployments.find(item => item.id === 'root-0')));
assert.match(short.text, /^\dm \d\ds$/, `seconds must be visible under an hour: ${short.text}`);

// Entitlement never resumes, so it must not show a countdown implying it will.
state.circuits = [{ ...quotaCircuit, state: 'open', remaining_seconds: 1200, diagnosis: {
  kind: 'entitlement', summary: 'Account not entitled to this model \u00b7 HTTP 403',
  action: 'fix_entitlement', retryable: false, reset_in_seconds: null,
} }];
const denied = deploymentHealth(routing.deployments.find(item => item.id === 'root-0'));
assert.equal(denied.label, 'Not entitled');
assert.equal(healthClock(denied), null);
assert.equal(healthLabel(denied), 'Not entitled');
// A six-day OpenAI plan reset must not print as 8210 minutes.
const { formatDuration } = await import('./dom.js');
assert.equal(formatDuration(495401), '5d 17h');
assert.equal(formatDuration(45), '45s');
assert.equal(formatDuration(90), '1m 30s');

state.circuits = [];
const healthy = deploymentHealth(routing.deployments.find(item => item.id === 'root-1'));
assert.equal(healthy.label, 'Available');
assert.equal(healthy.eligible, true);

// A deployment on a disabled provider must be honest: quiet tone, "Provider disabled", not eligible.
state.providers.set('provider', { id: 'provider', name: 'Provider', enabled: false });
const providerDisabled = deploymentHealth(routing.deployments.find(item => item.id === 'root-1'));
assert.equal(providerDisabled.label, 'Provider disabled');
assert.equal(providerDisabled.tone, 'quiet');
assert.equal(providerDisabled.eligible, false);

// A deployment with no matching provider must report "Missing provider", not eligible.
state.providers.delete('provider');
const prevRoutingProviders = state.routing.providers;
const prevDraftProviders = state.draft?.providers;
state.routing = { ...state.routing, providers: [] };
if (state.draft) state.draft = { ...state.draft, providers: [] };
const missingProvider = deploymentHealth(routing.deployments.find(item => item.id === 'root-1'));
assert.equal(missingProvider.label, 'Missing provider');
assert.equal(missingProvider.tone, 'quiet');
assert.equal(missingProvider.eligible, false);

// Restore provider for clean state
state.routing = { ...state.routing, providers: prevRoutingProviders };
if (state.draft) state.draft = { ...state.draft, providers: prevDraftProviders };
state.providers.set('provider', { id: 'provider', name: 'Provider', enabled: true });

// Bad credential circuit test
state.circuits = [{
  state: 'open',
  provider_id: 'provider',
  upstream_model: 'root-0-model',
  deployment_ids: ['root-0'],
  remaining_seconds: 1200,
  reason: '401 Unauthorized',
  diagnosis: {
    kind: 'authentication',
    summary: 'Credential rejected · HTTP 401',
    action: 'fix_credential',
    retryable: false,
    reset_in_seconds: null,
  },
  updated_at: Math.floor(Date.now() / 1000),
}];
const badCred = deploymentHealth(routing.deployments.find(item => item.id === 'root-0'));
assert.equal(badCred.label, 'Bad credential');
assert.ok(badCred.circuit);

console.log('routing arena execution rendering: ok');
