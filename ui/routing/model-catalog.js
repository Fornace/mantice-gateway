/* Provider model inventory for routing editors.
   The server-side discovery table is the cache. Opening a picker shows that cache
   immediately, then refreshes only that provider and replaces its cached rows. */
import { api, element } from './dom.js';
import { state } from './store.js';
import { cursorGrokSuggestions } from './reasoning.js';
import { syncFilterSelect } from '../shared/filter-select.js';

const inflight = new Map();

export function cachedProviderModels(providerId) {
  const models = (state.discovery || [])
    .filter(row => row.provider_id === providerId)
    .map(row => row.model_id)
    .filter(Boolean);
  if (providerId === 'cursor-subscription') models.push(...cursorGrokSuggestions());
  return [...new Set(models)].sort((left, right) => left.localeCompare(right));
}

function cacheProviderModels(providerId, models) {
  const discoveredAt = Math.floor(Date.now() / 1000);
  state.discovery = (state.discovery || []).filter(row => row.provider_id !== providerId);
  state.discovery.push(...models.map(modelId => ({
    provider_id: providerId,
    model_id: modelId,
    discovered_at: discoveredAt,
  })));
}

export async function refreshProviderModels(providerId) {
  if (!providerId) throw new Error('Choose a provider before refreshing models');
  if (inflight.has(providerId)) return inflight.get(providerId);
  const request = api(`/admin/providers/${encodeURIComponent(providerId)}/discover`, {
    method: 'POST',
  }).then(result => {
    if (result?.provider_id !== providerId || !Array.isArray(result.models)
      || !result.models.length || result.models.some(model => typeof model !== 'string' || !model.trim())) {
      throw new Error(`Invalid or empty model catalogue from ${providerId}`);
    }
    const models = [...new Set(result.models)];
    cacheProviderModels(providerId, models);
    return cachedProviderModels(providerId);
  }).finally(() => inflight.delete(providerId));
  inflight.set(providerId, request);
  return request;
}

export function providerModelOptions(providerId, current = '') {
  const models = cachedProviderModels(providerId);
  if (current && !models.includes(current)) models.push(current);
  return models.sort((left, right) => left.localeCompare(right));
}

export function fillModelSelect(select, providerId, current = '', placeholder = false) {
  // Discovery is inventory, not a default-model decision.
  placeholder ||= !current;
  const models = cachedProviderModels(providerId);
  if (current && !models.includes(current)) models.push(current);
  models.sort((left, right) => left.localeCompare(right));
  select.replaceChildren();
  if (placeholder) {
    select.append(element('option', { value: '', text: 'Choose a model…', disabled: true }));
  }
  for (const model of models) select.append(element('option', { value: model, text: model }));
  select.value = current && models.includes(current) ? current : placeholder ? '' : models[0] || '';
  if (select.parentElement?.classList?.contains('fs-wrap')) syncFilterSelect(select);
}

export async function refreshModelSelect(select, providerId, placeholder = false) {
  const selected = select.value;
  try {
    await refreshProviderModels(providerId);
    fillModelSelect(select, providerId, selected, placeholder);
    return { ok: true, error: '' };
  } catch (error) {
    return { ok: false, error: error?.message || 'refresh failed' };
  }
}
