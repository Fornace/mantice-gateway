import { executionStages } from './execution-chain.js';
import { state, currentConfig, deploymentHealth } from './store.js';

const MIN_REQUESTS = 20;
const RATE_MARGIN = 0.02;
const LATENCY_MARGIN = 0.15;

function deploymentKpis(deployment) {
  const stats = state.deploymentStats.get(deployment.id) || {};
  const requests = Number(stats.requests || 0);
  const successes = Number(stats.successes || 0);
  const latency = Number(stats.average_latency_ms || 0);
  return {
    requests,
    successRate: requests ? successes / requests : null,
    latency: latency > 0 ? latency : null,
    quarantined: !deploymentHealth(deployment).eligible,
  };
}

function betterCandidate(challenger, current) {
  const left = deploymentKpis(challenger);
  const right = deploymentKpis(current);
  if (left.quarantined || left.requests < MIN_REQUESTS || right.requests < MIN_REQUESTS) return null;
  if (left.successRate >= right.successRate + RATE_MARGIN) {
    return { reason: 'Higher success rate', left, right };
  }
  const ratesClose = Math.abs(left.successRate - right.successRate) < RATE_MARGIN;
  if (ratesClose && left.latency && right.latency
    && left.latency <= right.latency * (1 - LATENCY_MARGIN)) {
    return { reason: 'Lower latency', left, right };
  }
  return null;
}

export function suggestionForRoute(root, config = currentConfig()) {
  if (!root || !config) return null;
  for (const stage of executionStages(root, config)) {
    const enabled = stage.candidates.filter(candidate => candidate.enabled);
    const priorities = [...new Set(enabled.map(candidate => Number(candidate.priority)))]
      .sort((left, right) => left - right);
    const first = priorities[0];
    const current = enabled.find(candidate => Number(candidate.priority) === first);
    if (!current) continue;
    for (const challenger of enabled.filter(candidate => Number(candidate.priority) > first)) {
      const comparison = betterCandidate(challenger, current);
      if (!comparison) continue;
      return {
        id: `${stage.group}:${challenger.id}:${current.id}`,
        group: stage.group,
        deploymentId: challenger.id,
        currentId: current.id,
        targetPriority: first,
        reason: comparison.reason,
        challenger: comparison.left,
        current: comparison.right,
      };
    }
  }
  return null;
}

export function formatSuccess(value) {
  return value === null || value === undefined ? 'No data' : `${(value * 100).toFixed(1)}%`;
}

export function formatKpiLatency(value) {
  if (!value) return 'No data';
  return value < 1000 ? `${Math.round(value)} ms` : `${(value / 1000).toFixed(1)} s`;
}
