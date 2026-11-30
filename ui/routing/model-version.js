/* Cross-route model upgrades. A chosen newer version is mapped onto each provider's
   own discovered spelling, so `glm-5.3` can become `ZHIPU/GLM-5.3` where needed. */
import { cachedProviderModels } from './model-catalog.js';

function basename(model) {
  return String(model || '').trim().toLowerCase().split('/').at(-1);
}

function versionParts(model) {
  const name = basename(model);
  const match = name.match(/^(.*?)(\d+(?:\.\d+)+)(.*)$/);
  if (!match) return null;
  return {
    family: match[1].replace(/[-_.]+$/, ''),
    version: match[2].split('.').map(Number),
    suffix: match[3],
  };
}

function compareVersion(left, right) {
  const length = Math.max(left.length, right.length);
  for (let index = 0; index < length; index += 1) {
    const difference = (left[index] || 0) - (right[index] || 0);
    if (difference) return difference;
  }
  return 0;
}

export function isVersionUpgrade(current, next) {
  const left = versionParts(current);
  const right = versionParts(next);
  return Boolean(left && right
    && left.family === right.family
    && left.suffix === right.suffix
    && compareVersion(right.version, left.version) > 0);
}

function providerModelFor(providerId, selectedModel) {
  const selected = basename(selectedModel);
  return cachedProviderModels(providerId).find(model => basename(model) === selected) || null;
}

export function modelUpgradePlan(config, sourceId, selectedModel) {
  const source = config?.deployments?.find(item => item.id === sourceId);
  if (!source || !isVersionUpgrade(source.upstream_model, selectedModel)) return null;
  const current = basename(source.upstream_model);
  const compatible = [];
  const unavailable = [];
  for (const deployment of config.deployments || []) {
    if (basename(deployment.upstream_model) !== current) continue;
    const model = deployment.id === sourceId
      ? selectedModel
      : providerModelFor(deployment.provider_id, selectedModel);
    (model ? compatible : unavailable).push({ deployment, model });
  }
  return { source, selectedModel, compatible, unavailable };
}

function migrateGlm53Params(deployment) {
  const params = deployment.params ||= {};
  const directDisabled = params.thinking?.type === 'disabled';
  const extraDisabled = params.extra_body?.thinking?.type === 'disabled';
  if (!directDisabled && !extraDisabled) return;
  params.reasoning_effort = 'low';
  params.thinking = { type: 'enabled' };
  if (params.extra_body && typeof params.extra_body === 'object') {
    params.extra_body.thinking = { type: 'enabled' };
  }
}

export function applyModelVersion(deployment, model) {
  deployment.upstream_model = model;
  if (basename(model) === 'glm-5.3') migrateGlm53Params(deployment);
}

export function upgradePrompt(plan) {
  const from = plan.source.upstream_model;
  const count = plan.compatible.length;
  const skipped = plan.unavailable.length;
  const skippedCopy = skipped
    ? ` ${skipped} other destination${skipped === 1 ? '' : 's'} do not advertise this version and will stay unchanged.`
    : '';
  return `Update ${from} to ${plan.selectedModel} in all ${count} compatible destination${count === 1 ? '' : 's'}?${skippedCopy} Choose OK to update everywhere, or Cancel to update only this destination.`;
}
