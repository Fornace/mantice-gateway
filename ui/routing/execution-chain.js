function orderedCandidates(group, config) {
  return (config?.deployments || [])
    .filter(deployment => deployment.model_group === group)
    .slice()
    .sort((left, right) =>
      Number(left.priority) - Number(right.priority) || left.id.localeCompare(right.id));
}

export function executionStages(root, config) {
  if (!root || !config) return [];
  const stages = [];
  const seen = new Set();
  const directIndices = new Map(
    (config.fallbacks?.[root] || []).map((group, index) => [group, index]),
  );
  const pending = [{ group: root, depth: 0, source: null, directIndex: null }];
  while (pending.length) {
    const step = pending.pop();
    if (seen.has(step.group)) continue;
    seen.add(step.group);
    stages.push({
      ...step,
      directIndex: directIndices.get(step.group) ?? step.directIndex,
      number: stages.length + 1,
      fallbackNumber: stages.length,
      candidates: orderedCandidates(step.group, config),
    });
    const targets = config.fallbacks?.[step.group] || [];
    for (let index = targets.length - 1; index >= 0; index -= 1) {
      pending.push({
        group: targets[index],
        depth: step.depth + 1,
        source: step.group,
        directIndex: step.group === root ? index : null,
      });
    }
  }
  return stages;
}

export function executionGroupNames(root, config) {
  return new Set(executionStages(root, config).map(stage => stage.group));
}

export function executionDeployments(root, config) {
  return executionStages(root, config).flatMap(stage => stage.candidates);
}
