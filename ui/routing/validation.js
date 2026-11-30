export function fallbackCycleEdges(config) {
  const fallbacks = config?.fallbacks || {};
  function reaches(current, target, visited) {
    if (current === target) return true;
    if (visited.has(current)) return false;
    visited.add(current);
    return (fallbacks[current] || []).some(next => reaches(next, target, visited));
  }
  const cyclic = new Map();
  for (const [source, targets] of Object.entries(fallbacks)) {
    for (const target of targets) {
      if (reaches(target, source, new Set())) {
        cyclic.set(JSON.stringify([source, target]), [source, target]);
      }
    }
  }
  return cyclic;
}

export function validateRoutingDraft(config, current) {
  if (!config) return 'Routing configuration is unavailable.';
  const providers = config.providers || [];
  const groups = config.model_groups || [];
  const deployments = config.deployments || [];
  if (!providers.length || !groups.length || !deployments.length) {
    return 'Keep at least one provider, model group, and destination.';
  }
  const providerIds = new Set();
  for (const provider of providers) {
    if (!provider.id || providerIds.has(provider.id)) return `Duplicate or empty provider ID: ${provider.id || 'unknown'}.`;
    providerIds.add(provider.id);
  }
  const groupNames = new Set();
  const enabledGroups = new Set();
  for (const group of groups) {
    if (!group.name || groupNames.has(group.name)) return `Duplicate or empty model group: ${group.name || 'unknown'}.`;
    groupNames.add(group.name);
    if (group.enabled) enabledGroups.add(group.name);
  }
  const deploymentIds = new Set();
  for (const deployment of deployments) {
    if (!deployment.id || deploymentIds.has(deployment.id)) return `Duplicate or empty deployment ID: ${deployment.id || 'unknown'}.`;
    deploymentIds.add(deployment.id);
    if (!providerIds.has(deployment.provider_id)) return `${deployment.id} references a missing provider.`;
    if (!groupNames.has(deployment.model_group) && !deployment.model_group.endsWith('/*')) return `${deployment.id} references a missing group.`;
    if (!Number.isInteger(Number(deployment.priority)) || Number(deployment.priority) < 0) return `${deployment.id} needs a non-negative priority.`;
    if (!Number.isInteger(Number(deployment.weight)) || Number(deployment.weight) < 1) return `${deployment.id} needs a positive whole-number weight.`;
    if (deployment.input_cost_per_token != null
      && (!Number.isFinite(Number(deployment.input_cost_per_token)) || Number(deployment.input_cost_per_token) < 0)) return `${deployment.id} needs a non-negative input cost.`;
    if (deployment.output_cost_per_token != null
      && (!Number.isFinite(Number(deployment.output_cost_per_token)) || Number(deployment.output_cost_per_token) < 0)) return `${deployment.id} needs a non-negative output cost.`;
    if (deployment.params !== undefined
      && (!deployment.params || Array.isArray(deployment.params) || typeof deployment.params !== 'object')) return `${deployment.id} params must be a JSON object.`;
  }
  const existingCollisions = new Set(
    Object.keys(current?.aliases || {})
      .filter(alias => (current?.model_groups || []).some(group => group.name === alias)),
  );
  for (const [alias, target] of Object.entries(config.aliases || {})) {
    if (!alias) return 'Alias names cannot be empty.';
    if (groupNames.has(alias) && !existingCollisions.has(alias)) return `Alias ${alias} conflicts with a model group.`;
    if (!groupNames.has(target)) return `Alias ${alias} references missing group ${target}.`;
    if (!enabledGroups.has(target)) return `Alias ${alias} must target an enabled group.`;
  }
  for (const [source, targets] of Object.entries(config.fallbacks || {})) {
    if (!groupNames.has(source)) return `Fallback source ${source} is not a model group.`;
    if (!Array.isArray(targets)) return `Fallback ${source} must be a list.`;
    if (new Set(targets).size !== targets.length) return `${source} contains a duplicate fallback.`;
    for (const target of targets) {
      if (target === source) return `${source} cannot fall back to itself.`;
      if (!groupNames.has(target)) return `${source} references missing fallback ${target}.`;
      if (enabledGroups.has(source) && !enabledGroups.has(target)) return `${source} references disabled fallback ${target}.`;
    }
  }
  const existingCycles = fallbackCycleEdges(current);
  for (const [key, [source, target]] of fallbackCycleEdges(config)) {
    if (!existingCycles.has(key)) return `Routing update introduces a fallback cycle through ${source} and ${target}.`;
  }
  return '';
}
