/* Draft-routing move operations: priority shifts, fallback reorders, and
   cross-group destination moves. Split from editor.js by responsibility. */
import { toast } from './dom.js';
import { state, selectedRoute, markDirty } from './store.js';
import {
  groupTiers, makeRoomForTier, moveThroughTiers, normalizeGroupPriorities,
} from './priorities.js';

export function findDraftDeployment(id) {
  return state.draft?.deployments?.find(deployment => deployment.id === id) || null;
}

function parseMove(value) {
  const separator = value.lastIndexOf(':');
  return [value.slice(0, separator), Number(value.slice(separator + 1))];
}
export { parseMove };

export function moveDeploymentPriority(id, direction) {
  const deployment = findDraftDeployment(id);
  if (!deployment || state.recovering) return;
  if (moveThroughTiers(state.draft, deployment.model_group, id, direction)) markDirty();
}

export function moveFallback(index, direction) {
  if (state.recovering) return;
  const route = selectedRoute();
  const chain = route ? state.draft?.fallbacks?.[route.target] : null;
  const next = index + direction;
  if (!chain || next < 0 || next >= chain.length) return;
  [chain[index], chain[next]] = [chain[next], chain[index]];
  markDirty();
}

export function moveFallbackTo(index, target) {
  if (state.recovering) return;
  const route = selectedRoute();
  const chain = route ? state.draft?.fallbacks?.[route.target] : null;
  if (!chain || index === target || target < 0 || target >= chain.length) return;
  const [item] = chain.splice(index, 1);
  chain.splice(target, 0, item);
  markDirty();
}

export function moveDeploymentToStage(id, group, priority) {
  const deployment = findDraftDeployment(id);
  if (!deployment || state.recovering) return;
  if (!group || !Number.isInteger(priority) || priority < 0) return;
  if (deployment.model_group === group && Number(deployment.priority) === priority) return;
  const source = deployment.model_group;
  deployment.model_group = group;
  deployment.priority = priority;
  if (source !== group) normalizeGroupPriorities(state.draft, source);
  markDirty();
}

export function moveDeploymentToNewTier(id, group, index) {
  const deployment = findDraftDeployment(id);
  if (!deployment || state.recovering || !group) return;
  const source = deployment.model_group;
  const tiers = groupTiers(state.draft, group);
  const current = tiers.findIndex(tier => tier.candidates.some(item => item.id === id));
  if (source === group && current >= 0 && tiers[current].candidates.length === 1
    && (index === current || index === current + 1)) return;
  deployment.model_group = group;
  deployment.priority = makeRoomForTier(state.draft, group, index);
  if (source !== group) normalizeGroupPriorities(state.draft, source);
  normalizeGroupPriorities(state.draft, group);
  markDirty();
}

export function moveDeploymentToGroup(id, group) {
  const deployment = findDraftDeployment(id);
  if (!deployment || state.recovering || !group || deployment.model_group === group) return;
  moveDeploymentToNewTier(id, group, groupTiers(state.draft, group).length);
  toast(`Moved ${deployment.upstream_model} to ${group}.`);
}
