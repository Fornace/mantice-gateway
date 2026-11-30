/* Priority tiers for one model group. A tier is the set of candidates that share
   a priority: they run together, load-balanced by weight. Tiers run in order.
   Stored priorities are kept contiguous (0..n-1) so removing a candidate collapses
   the hole instead of leaving gaps like P1, P2, P4, P5. */

export function groupTiers(config, group) {
  const byPriority = new Map();
  for (const deployment of config?.deployments || []) {
    if (deployment.model_group !== group) continue;
    const priority = Number(deployment.priority) || 0;
    if (!byPriority.has(priority)) byPriority.set(priority, []);
    byPriority.get(priority).push(deployment);
  }
  return [...byPriority.entries()]
    .sort(([left], [right]) => left - right)
    .map(([priority, candidates]) => ({
      priority,
      candidates: candidates.sort((left, right) => left.id.localeCompare(right.id)),
    }));
}

/* Renumber tiers to 0..n-1, preserving their order and membership. */
export function normalizeGroupPriorities(config, group) {
  let changed = false;
  groupTiers(config, group).forEach((tier, index) => {
    for (const candidate of tier.candidates) {
      if (Number(candidate.priority) === index) continue;
      candidate.priority = index;
      changed = true;
    }
  });
  return changed;
}

export function tierIndexOf(config, group, id) {
  return groupTiers(config, group).findIndex(tier =>
    tier.candidates.some(candidate => candidate.id === id));
}

/* Open a slot for a brand-new tier at `index`, pushing later tiers back.
   Returns the priority value the new tier should use. */
export function makeRoomForTier(config, group, index) {
  const tiers = groupTiers(config, group);
  const position = Math.max(0, Math.min(index, tiers.length));
  tiers.forEach((tier, current) => {
    const next = current < position ? current : current + 1;
    for (const candidate of tier.candidates) candidate.priority = next;
  });
  return position;
}

/* Priority value stored for the tier at `index`, or null when it does not exist. */
export function tierPriority(config, group, index) {
  const tier = groupTiers(config, group)[index];
  return tier ? tier.priority : null;
}

function renumber(order) {
  order.forEach((candidates, index) => {
    for (const candidate of candidates) candidate.priority = index;
  });
}

/* Move a candidate one step through the tier order.
   Alone in its tier  → the two tiers swap places.
   Sharing its tier   → it joins the neighbouring tier, or splits into a new tier
                        of its own when it is already at the first/last tier. */
export function moveThroughTiers(config, group, id, direction) {
  const tiers = groupTiers(config, group);
  const from = tiers.findIndex(tier => tier.candidates.some(item => item.id === id));
  if (from < 0) return false;
  const candidate = tiers[from].candidates.find(item => item.id === id);
  const alone = tiers[from].candidates.length === 1;
  const to = from + direction;
  if (to < 0 || to >= tiers.length) {
    if (alone) return false;
    candidate.priority = makeRoomForTier(config, group, direction < 0 ? 0 : tiers.length);
    normalizeGroupPriorities(config, group);
    return true;
  }
  if (alone) {
    const order = tiers.map(tier => tier.candidates);
    [order[from], order[to]] = [order[to], order[from]];
    renumber(order);
    return true;
  }
  candidate.priority = tiers[to].priority;
  normalizeGroupPriorities(config, group);
  return true;
}
