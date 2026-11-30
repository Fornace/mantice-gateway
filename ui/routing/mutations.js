function text(value, label) {
  const normalized = String(value || '').trim();
  if (!normalized) throw new Error(`${label} is required.`);
  return normalized;
}

function group(config, name) {
  return (config.model_groups || []).find(item => item.name === name) || null;
}

export function groupDependencies(config, name) {
  const deployments = (config.deployments || [])
    .filter(item => item.model_group === name).map(item => item.id);
  const aliases = Object.entries(config.aliases || {})
    .filter(([, target]) => target === name).map(([alias]) => alias);
  const fallbackSources = Object.entries(config.fallbacks || {})
    .filter(([source, targets]) => source === name && targets.length).map(([source]) => source);
  const fallbackParents = Object.entries(config.fallbacks || {})
    .filter(([, targets]) => targets.includes(name)).map(([source]) => source);
  return { deployments, aliases, fallbackSources, fallbackParents };
}

export function createGroup(config, values) {
  const name = text(values.name, 'Group name');
  if (group(config, name) || Object.hasOwn(config.aliases || {}, name)) {
    throw new Error(`Route name ${name} already exists.`);
  }
  const created = {
    name,
    mode: text(values.mode || 'chat', 'Mode'),
    enabled: Boolean(values.enabled),
    public: Boolean(values.public),
    auto_optimize: Boolean(values.auto_optimize),
  };
  config.model_groups.push(created);
  config.fallbacks ||= {};
  config.fallbacks[name] ||= [];
  return created;
}

export function renameGroup(config, oldName, newName) {
  const normalizedNew = text(newName, 'Group name');
  if (normalizedNew === oldName) return group(config, oldName);
  if (group(config, normalizedNew) || Object.hasOwn(config.aliases || {}, normalizedNew)) {
    throw new Error(`Route name ${normalizedNew} already exists.`);
  }
  const existing = group(config, oldName);
  if (!existing) throw new Error(`Model group ${oldName} was not found.`);
  existing.name = normalizedNew;

  for (const dep of (config.deployments || [])) {
    if (dep.model_group === oldName) dep.model_group = normalizedNew;
  }

  for (const g of (config.model_groups || [])) {
    if (Array.isArray(g.fallback_tiers)) {
      for (const tier of g.fallback_tiers) {
        if (Array.isArray(tier)) {
          for (let i = 0; i < tier.length; i++) {
            if (tier[i] === oldName) tier[i] = normalizedNew;
          }
        }
      }
    }
  }

  if (config.fallbacks) {
    if (Object.hasOwn(config.fallbacks, oldName)) {
      config.fallbacks[normalizedNew] = config.fallbacks[oldName];
      delete config.fallbacks[oldName];
    }
    for (const targets of Object.values(config.fallbacks)) {
      if (Array.isArray(targets)) {
        for (let i = 0; i < targets.length; i++) {
          if (targets[i] === oldName) targets[i] = normalizedNew;
        }
      }
    }
  }

  if (config.aliases) {
    for (const [alias, target] of Object.entries(config.aliases)) {
      if (target === oldName) config.aliases[alias] = normalizedNew;
    }
  }

  if (config.routes) {
    for (const [r, target] of Object.entries(config.routes)) {
      if (target === oldName) config.routes[r] = normalizedNew;
    }
  }

  return existing;
}

export function updateGroup(config, name, values) {
  let currentName = name;
  if (values.name && values.name !== name) {
    renameGroup(config, name, values.name);
    currentName = values.name;
  }
  const existing = group(config, currentName);
  if (!existing) throw new Error(`Model group ${currentName} was not found.`);
  const enabled = Boolean(values.enabled);
  if (!enabled) {
    const dependencies = groupDependencies(config, currentName);
    const enabledParents = dependencies.fallbackParents.filter(parent => group(config, parent)?.enabled);
    if (dependencies.aliases.length || enabledParents.length) {
      throw new Error(`Retarget aliases and enabled fallbacks before disabling ${currentName}.`);
    }
  }
  Object.assign(existing, {
    mode: text(values.mode || existing.mode, 'Mode'),
    enabled,
    public: Boolean(values.public),
    auto_optimize: Boolean(values.auto_optimize),
  });
  return existing;
}

export function deleteGroup(config, name, cascade = false) {
  if (!group(config, name)) throw new Error(`Model group ${name} was not found.`);
  const dependencies = groupDependencies(config, name);
  const count = Object.values(dependencies).reduce((sum, items) => sum + items.length, 0);
  if (count && !cascade) {
    throw new Error(`${name} has ${count} routing dependencies. Confirm cascade deletion.`);
  }
  config.model_groups = config.model_groups.filter(item => item.name !== name);
  config.deployments = config.deployments.filter(item => item.model_group !== name);
  for (const alias of dependencies.aliases) delete config.aliases[alias];
  delete config.fallbacks[name];
  for (const targets of Object.values(config.fallbacks || {})) {
    let index;
    while ((index = targets.indexOf(name)) >= 0) targets.splice(index, 1);
  }
  return dependencies;
}

export function createAlias(config, values) {
  const name = text(values.name, 'Alias name');
  if (Object.hasOwn(config.aliases || {}, name) || group(config, name)) {
    throw new Error(`Route name ${name} already exists.`);
  }
  updateAlias(config, name, values.target, true);
  return name;
}

export function updateAlias(config, name, target, creating = false) {
  const normalized = text(target, 'Alias target');
  if (!creating && !Object.hasOwn(config.aliases || {}, name)) {
    throw new Error(`Alias ${name} was not found.`);
  }
  const targetGroup = group(config, normalized);
  if (!targetGroup) throw new Error(`Alias target ${normalized} was not found.`);
  if (!targetGroup.enabled) throw new Error(`Alias target ${normalized} is disabled.`);
  config.aliases ||= {};
  config.aliases[name] = normalized;
  return normalized;
}

export function deleteAlias(config, name) {
  if (!Object.hasOwn(config.aliases || {}, name)) throw new Error(`Alias ${name} was not found.`);
  delete config.aliases[name];
}

export function updateDeployment(config, id, values) {
  const deployment = (config.deployments || []).find(item => item.id === id);
  if (!deployment) throw new Error(`Destination ${id} was not found.`);
  const providerId = text(values.provider_id, 'Provider');
  const modelGroup = text(values.model_group, 'Model group');
  if (!(config.providers || []).some(provider => provider.id === providerId)) {
    throw new Error(`Provider ${providerId} was not found.`);
  }
  if (!group(config, modelGroup)) throw new Error(`Model group ${modelGroup} was not found.`);
  const priority = Number(values.priority);
  const weight = Number(values.weight);
  const inputCost = Number(values.input_cost_per_token);
  const outputCost = Number(values.output_cost_per_token);
  if (!Number.isInteger(priority) || priority < 0) throw new Error('Priority must be a non-negative integer.');
  if (!Number.isInteger(weight) || weight < 1) throw new Error('Weight must be a positive integer.');
  if (!Number.isFinite(inputCost) || inputCost < 0) throw new Error('Input cost must be non-negative.');
  if (!Number.isFinite(outputCost) || outputCost < 0) throw new Error('Output cost must be non-negative.');
  if (!values.params || Array.isArray(values.params) || typeof values.params !== 'object') {
    throw new Error('Params must be a JSON object.');
  }
  Object.assign(deployment, {
    provider_id: providerId,
    upstream_model: text(values.upstream_model, 'Upstream model'),
    model_group: modelGroup,
    priority,
    weight,
    enabled: Boolean(values.enabled),
    input_cost_per_token: inputCost,
    output_cost_per_token: outputCost,
    params: structuredClone(values.params),
  });
  return deployment;
}

export function createDeployment(config, values) {
  const providerId = text(values.provider_id, 'Provider');
  const modelGroup = text(values.model_group, 'Model group');
  const upstreamModel = text(values.upstream_model, 'Upstream model');
  if (!(config.providers || []).some(provider => provider.id === providerId)) {
    throw new Error(`Provider ${providerId} was not found.`);
  }
  if (!group(config, modelGroup)) throw new Error(`Model group ${modelGroup} was not found.`);
  const priority = Number(values.priority ?? 0);
  const weight = Number(values.weight ?? 1);
  if (!Number.isInteger(priority) || priority < 0) throw new Error('Priority must be a non-negative integer.');
  if (!Number.isInteger(weight) || weight < 1) throw new Error('Weight must be a positive integer.');
  const baseId = `${modelGroup}:${providerId}:${upstreamModel}`.replace(/[^a-zA-Z0-9:._-]/g, '-');
  let id = baseId;
  let seq = 2;
  const existing = new Set((config.deployments || []).map(item => item.id));
  while (existing.has(id)) {
    id = `${baseId}-${seq++}`;
  }
  const created = {
    id,
    provider_id: providerId,
    upstream_model: upstreamModel,
    model_group: modelGroup,
    priority,
    weight,
    enabled: values.enabled !== false,
    input_cost_per_token: Number(values.input_cost_per_token || 0),
    output_cost_per_token: Number(values.output_cost_per_token || 0),
    params: values.params && typeof values.params === 'object' ? structuredClone(values.params) : {},
  };
  config.deployments ||= [];
  config.deployments.push(created);
  return created;
}

export function deleteDeployment(config, id) {
  const before = (config.deployments || []).length;
  config.deployments = (config.deployments || []).filter(item => item.id !== id);
  if (config.deployments.length === before) throw new Error(`Destination ${id} was not found.`);
}

export function addFallback(config, source, target) {
  const src = text(source, 'Route');
  const dst = text(target, 'Fallback route');
  if (src === dst) throw new Error('A route cannot fall back to itself.');
  if (!group(config, src) || !group(config, dst)) throw new Error('Route not found.');
  config.fallbacks ||= {};
  config.fallbacks[src] ||= [];
  if (!config.fallbacks[src].includes(dst)) config.fallbacks[src].push(dst);
}

export function removeFallback(config, source, target) {
  if (!config.fallbacks?.[source]) return;
  config.fallbacks[source] = config.fallbacks[source].filter(item => item !== target);
}
