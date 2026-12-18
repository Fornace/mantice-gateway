/* Adding a destination, including in the middle of an existing chain.
   Position is expressed in tiers, not raw priority numbers:
     join:<priority>  → run in parallel with an existing tier
     tier:<index>     → become a new tier at that position, pushing later tiers back */
import { providerToggle } from '../shared/provider-toggle.js';
import { bindFilterInput, syncFilterSelect } from '../shared/filter-select.js';
import { byId, element, toast } from './dom.js';
import { state, currentConfig, selectedRoute, markDirty } from './store.js';
import { groupTiers, makeRoomForTier, normalizeGroupPriorities } from './priorities.js';
import { providerModelOptions, refreshProviderModels } from './model-catalog.js';

let pending = null;
let modelCombo = null;

function positionOptions(group) {
  const tiers = groupTiers(state.draft, group);
  const options = [];
  tiers.forEach((tier, index) => {
    options.push({ value: `tier:${index}`, label: `New tier before P${index + 1}` });
    options.push({
      value: `join:${tier.priority}`,
      label: `Join P${index + 1} · load-balanced with ${tier.candidates.length} existing`,
    });
  });
  options.push({
    value: `tier:${tiers.length}`,
    label: tiers.length ? `New tier after P${tiers.length} (last)` : 'First tier',
  });
  return options;
}

function describe(group, value) {
  const [mode, raw] = String(value).split(':');
  const tiers = groupTiers(state.draft, group);
  if (mode === 'join') {
    const index = tiers.findIndex(tier => tier.priority === Number(raw));
    return `Runs in parallel with P${index + 1} of ${group}, splitting that tier's traffic by weight.`;
  }
  const index = Number(raw);
  if (index >= tiers.length) return `Runs last in ${group}, after every existing tier.`;
  return `Becomes the new P${index + 1} of ${group}; the current P${index + 1} and everything after it shift down one place.`;
}

/* Render cached discovery immediately. The provider picker refreshes this cache
   lazily when the operator opens or focuses the model field. */
export function updateDeploymentModels() {
  const providerId = byId('deploymentProvider').value;
  const provider = currentConfig()?.providers.find(item => item.id === providerId);
  byId('deploymentProviderState').replaceChildren(...(provider ? [providerToggle(provider, state.recovering)] : []));
  const count = fillModelSuggestions(providerId);
  byId('deploymentModel').value = '';
  byId('deploymentModelStatus').textContent = count ? 'Cached models.' : 'Enter a model ID.';
}

function fillModelSuggestions(providerId) {
  const models = providerModelOptions(providerId);
  byId('deploymentModelOptions')?.replaceChildren(
    ...models.map(model => element('option', { value: model })));
  modelCombo?.refresh();
  return models.length;
}

export async function refreshDeploymentModels() {
  const providerId = byId('deploymentProvider').value;
  const dialog = byId('deploymentDialog');
  if (!pending || !dialog.open || !providerId || pending.refresh?.providerId === providerId) return;
  // Keep the successful request for this selection so focusing the field
  // after choosing a provider doesn't discover the same models twice.
  // An older request may still finish after a switch, close, or reopen.
  const refresh = { providerId };
  pending.refresh = refresh;
  byId('deploymentModelStatus').textContent = 'Refreshing models…';
  let failure;
  try {
    await refreshProviderModels(providerId);
  } catch (error) {
    failure = error;
  }
  if (pending?.refresh !== refresh || !dialog.isConnected || !dialog.open) return;
  if (failure) pending.refresh = null;
  const count = fillModelSuggestions(providerId);
  byId('deploymentModelStatus').textContent = failure
    ? `Refresh failed: ${failure.message}. ${count ? 'Showing cached models.' : 'Enter a model ID.'}`
    : 'Models refreshed.';
}

function renderPosition(group, selected) {
  const select = byId('deploymentPosition');
  select.replaceChildren();
  for (const option of positionOptions(group)) {
    select.append(element('option', { value: option.value, text: option.label }));
  }
  const options = [...select.options].map(option => option.value);
  select.value = options.includes(selected) ? selected : options.at(-1);
  byId('deploymentPositionNote').textContent = describe(group, select.value);
}

export function refreshPositionNote() {
  const group = pending?.group || selectedRoute()?.target;
  if (!group) return;
  byId('deploymentPositionNote').textContent = describe(group, byId('deploymentPosition').value);
}

/* target: null for the header button, or { group, mode, value } from a tier/gap control. */
export function showDeploymentDialog(target = null) {
  if (state.recovering) return;
  const route = selectedRoute();
  const group = target?.group || route?.target;
  if (!group) return;
  pending = { group };
  const select = byId('deploymentProvider');
  select.replaceChildren();
  for (const provider of currentConfig()?.providers || []) {
    select.append(element('option', { value: provider.id, text: `${provider.name || provider.id}${provider.enabled ? '' : ' (disabled)'}` }));
  }
  syncFilterSelect(select, { mono: false, placeholder: 'Filter providers...', emptyText: 'No matching providers' });
  modelCombo = bindFilterInput(
    byId('deploymentModel'),
    () => providerModelOptions(byId('deploymentProvider').value),
    { mono: true, emptyText: 'No cached models' },
  );
  updateDeploymentModels();
  renderPosition(group, target ? `${target.mode}:${target.value}` : null);
  byId('deploymentWeight').value = '1';
  byId('deploymentGroupName').textContent = group;
  byId('deploymentDialog').showModal();
  byId('deploymentModel').focus();
}

export function closeDeploymentDialog() {
  pending = null;
  modelCombo?.close();
  byId('deploymentDialog').close();
}

export function insertPosition(group, value) {
  const [mode, raw] = String(value).split(':');
  if (mode === 'join') return Number(raw);
  return makeRoomForTier(state.draft, group, Number(raw));
}

function uniqueId(provider, model) {
  const slug = `${provider}-${model}`.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-|-$/g, '');
  const base = slug || 'destination';
  let id = base;
  let suffix = 2;
  while (state.draft.deployments.some(item => item.id === id)) id = `${base}-${suffix++}`;
  return id;
}

export function addDeployment(event) {
  event.preventDefault();
  const confirmBtn = byId('confirmDeployment');
  if (confirmBtn?.disabled) return;
  if (state.recovering) return toast('Wait for routing reconciliation to finish.');
  const route = selectedRoute();
  const group = pending?.group || route?.target;
  const provider = byId('deploymentProvider').value;
  const model = byId('deploymentModel').value.trim();
  const weight = Number(byId('deploymentWeight').value);
  const position = byId('deploymentPosition').value;
  if (!group || !provider || !model) return toast('Provider and upstream model are required.');
  if (!Number.isInteger(weight) || weight < 1) return toast('Weight must be a whole number of at least 1.');
  if (confirmBtn) confirmBtn.disabled = true;
  console.log('[routing] Adding destination:', { group, provider, model, weight, position });
  try {
    const priority = insertPosition(group, position);
    const id = uniqueId(provider, model);
    state.draft.deployments.push({
      id,
      provider_id: provider,
      model_group: group,
      upstream_model: model,
      priority,
      weight,
      enabled: true,
      input_cost_per_token: 0,
      output_cost_per_token: 0,
      params: {},
    });
    normalizeGroupPriorities(state.draft, group);
    closeDeploymentDialog();
    markDirty();
    toast(`Publishing ${model} to ${group}…`);
  } catch (err) {
    console.error('[routing] Add destination error:', err);
    toast(err.message);
  } finally {
    if (confirmBtn) confirmBtn.disabled = false;
  }
}
