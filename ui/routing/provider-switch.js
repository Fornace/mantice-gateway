import { byId, element, toast } from './dom.js';
import { state, markDirty } from './store.js';
import { providerModelOptions, refreshProviderModels } from './model-catalog.js';
import { bindFilterInput } from '../shared/filter-select.js';

let pending = null;
let switchCombo = null;

function fillModels(providerId) {
  const models = providerModelOptions(providerId);
  byId('switchProviderModels')?.replaceChildren(
    ...models.map(model => element('option', { value: model })));
  switchCombo?.refresh();
  return models.length;
}

export async function openProviderSwitch(id, providerId) {
  if (state.recovering) return;
  const deployment = state.draft?.deployments?.find(item => item.id === id);
  const provider = state.draft?.providers?.find(item => item.id === providerId);
  if (!deployment || !provider) return toast('Destination or provider no longer exists.');
  pending = { id, providerId, originalProvider: deployment.provider_id, originalModel: deployment.upstream_model };
  const opened = pending;
  const field = byId('switchProviderModel');
  byId('switchProviderName').value = provider.name || provider.id;
  field.value = '';
  field.placeholder = 'Filter or enter a model ID';
  switchCombo = bindFilterInput(
    field,
    () => providerModelOptions(pending?.providerId || providerId),
    { mono: true, emptyText: 'No cached models' },
  );
  fillModels(providerId);
  byId('switchProviderStatus').textContent = 'Refreshing models…';
  byId('switchProviderDialog').showModal();
  field.focus();
  try {
    await refreshProviderModels(providerId);
    if (pending !== opened) return;
    fillModels(providerId);
    byId('switchProviderStatus').textContent = 'Select or enter a model ID.';
  } catch (error) {
    if (pending !== opened) return;
    const count = fillModels(providerId);
    byId('switchProviderStatus').textContent = count
      ? `Refresh failed: ${error.message}. Cached models are available.`
      : `Refresh failed: ${error.message}. Enter a model ID.`;
  }
}

function save(event) {
  event.preventDefault();
  if (!pending) return;
  if (state.recovering) return toast('Wait for routing reconciliation to finish.');
  const deployment = state.draft?.deployments?.find(item => item.id === pending.id);
  const provider = state.draft?.providers?.find(item => item.id === pending.providerId);
  const model = byId('switchProviderModel').value.trim();
  if (!deployment || !provider || deployment.provider_id !== pending.originalProvider
      || deployment.upstream_model !== pending.originalModel) {
    toast('Destination changed. Close and choose the provider again.');
    return;
  }
  if (!model) return toast('Choose a model.');
  deployment.provider_id = provider.id;
  deployment.upstream_model = model;
  byId('switchProviderDialog').close();
  pending = null;
  markDirty();
}

export function bindProviderSwitch(signal) {
  byId('switchProviderForm').addEventListener('submit', save, { signal });
  byId('cancelProviderSwitch').addEventListener('click', () => byId('switchProviderDialog').close(), { signal });
  byId('switchProviderDialog').addEventListener('close', () => {
    if (!byId('switchProviderDialog').open) pending = null;
  }, { signal });
}
