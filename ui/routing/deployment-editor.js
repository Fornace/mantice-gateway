import { byId, clear, element, toast } from './dom.js';
import { state, markDirty } from './store.js';
import { providerToggle } from '../shared/provider-toggle.js';
import { bindFilterInput, syncFilterSelect } from '../shared/filter-select.js';
import { providerModelOptions, refreshProviderModels } from './model-catalog.js';
import { updateDeployment } from './mutations.js';
import { configuredEffort, isCursorGrok, setGrokTierByEffort, setThinkingEffort, thinkingOptions } from './reasoning.js';

let editingId = '';
let editingSnapshot = '';
let editModelCombo = null;

function renderProviderState() {
  const provider = state.draft?.providers.find(item => item.id === byId('editDeploymentProvider').value);
  const mount = clear(byId('editDeploymentProviderState'));
  if (provider) mount.append(providerToggle(provider, state.recovering));
}

function option(value, label) {
  return element('option', { value, text: label });
}

function populateThinkingSelect(deployment) {
  const select = byId('editDeploymentThinking');
  if (!select) return;
  clear(select);
  const cardEntry = state.modelCards.get(deployment.id);
  const group = state.draft?.model_groups?.find(g => g.name === deployment.model_group);
  const mode = String(group?.mode || 'chat');
  const allowGeneric = mode === 'chat' || mode === 'hybrid';
  const current = configuredEffort(deployment);
  const { supported, options } = thinkingOptions(cardEntry, null, {
    allowGeneric: allowGeneric || isCursorGrok(deployment),
    currentEffort: current,
  });
  if (!supported) {
    select.append(option('', 'Not supported by model'));
    select.value = '';
    select.disabled = true;
    return;
  }
  select.disabled = false;
  for (const opt of options) {
    select.append(option(opt.value, opt.label));
  }
  select.value = current;
}

function syncThinkingToParamsJson() {
  const select = byId('editDeploymentThinking');
  const textarea = byId('editDeploymentParams');
  if (!select || !textarea || select.disabled) return;
  const deployment = state.draft?.deployments?.find(item => item.id === editingId);
  if (deployment && isCursorGrok({ ...deployment, provider_id: byId('editDeploymentProvider').value, upstream_model: byId('editDeploymentModel').value })) {
    const temp = {
      provider_id: byId('editDeploymentProvider').value,
      upstream_model: byId('editDeploymentModel').value,
    };
    if (setGrokTierByEffort(temp, select.value)) {
      byId('editDeploymentModel').value = temp.upstream_model;
    }
    return;
  }
  try {
    const parsed = JSON.parse(textarea.value || '{}');
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return;
    const temp = { params: { ...parsed } };
    setThinkingEffort(temp, select.value);
    textarea.value = JSON.stringify(temp.params, null, 2);
  } catch {
    // Keep user's in-progress JSON intact if invalid while typing.
  }
}

export function openDeploymentEditor(id, providerId = null) {
  if (state.recovering) return;
  const deployment = state.draft?.deployments?.find(item => item.id === id);
  if (!deployment) return toast(`Destination ${id} was not found.`);
  const selectedProvider = providerId ?? deployment.provider_id;
  if (!state.draft.providers.some(provider => provider.id === selectedProvider)) {
    return toast(`Provider ${selectedProvider} was not found.`);
  }
  editingId = id;
  editingSnapshot = JSON.stringify(deployment);
  byId('editDeploymentTitle').textContent = `Edit ${id}`;
  const providers = clear(byId('editDeploymentProvider'));
  for (const provider of state.draft.providers) {
    providers.append(option(provider.id, `${provider.name || provider.id}${provider.enabled ? '' : ' (disabled)'}`));
  }
  providers.value = selectedProvider;
  syncFilterSelect(providers, { mono: false, placeholder: 'Filter providers...', emptyText: 'No matching providers' });
  renderProviderState();
  const groups = clear(byId('editDeploymentGroup'));
  for (const group of state.draft.model_groups) {
    groups.append(option(group.name, `${group.name}${group.enabled ? '' : ' (disabled)'}`));
  }
  groups.value = deployment.model_group;
  syncFilterSelect(groups, { mono: true, placeholder: 'Filter routes...', emptyText: 'No matching routes' });
  byId('editDeploymentModel').value = selectedProvider === deployment.provider_id
    ? deployment.upstream_model : '';
  editModelCombo = bindFilterInput(
    byId('editDeploymentModel'),
    () => providerModelOptions(byId('editDeploymentProvider').value, byId('editDeploymentModel').value.trim()),
    { mono: true, emptyText: 'No cached models' },
  );
  void refreshProviderModels(selectedProvider).then(() => editModelCombo?.refresh()).catch(() => {});
  byId('editDeploymentPriority').value = String(deployment.priority);
  byId('editDeploymentWeight').value = String(deployment.weight);
  byId('editDeploymentEnabled').checked = deployment.enabled;
  byId('editDeploymentInputCost').value = String(deployment.input_cost_per_token ?? 0);
  byId('editDeploymentOutputCost').value = String(deployment.output_cost_per_token ?? 0);
  byId('editDeploymentParams').value = JSON.stringify(deployment.params || {}, null, 2);
  populateThinkingSelect(deployment);
  byId('deploymentEditDialog').showModal();
  if (selectedProvider !== deployment.provider_id) byId('editDeploymentModel').focus();
}

function save(event) {
  event.preventDefault();
  const submitBtn = byId('deploymentEditForm')?.querySelector('button[type="submit"]');
  if (submitBtn?.disabled) return;
  if (submitBtn) submitBtn.disabled = true;
  try {
    if (state.recovering) throw new Error('Wait for routing reconciliation to finish.');
    const current = state.draft?.deployments?.find(item => item.id === editingId);
    if (!current) {
      throw new Error('Destination no longer exists. Close and reopen the editor.');
    }
    const params = JSON.parse(byId('editDeploymentParams').value || '{}');
    updateDeployment(state.draft, editingId, {
      provider_id: byId('editDeploymentProvider').value,
      upstream_model: byId('editDeploymentModel').value,
      model_group: byId('editDeploymentGroup').value,
      priority: byId('editDeploymentPriority').value,
      weight: byId('editDeploymentWeight').value,
      enabled: byId('editDeploymentEnabled').checked,
      input_cost_per_token: byId('editDeploymentInputCost').value,
      output_cost_per_token: byId('editDeploymentOutputCost').value,
      params,
    });
    byId('deploymentEditDialog').close();
    markDirty();
    toast(`${editingId} saved.`);
    editingId = '';
    editingSnapshot = '';
  } catch (error) {
    toast(`Destination not saved: ${error.message}`);
  } finally {
    if (submitBtn) submitBtn.disabled = false;
  }
}

function click(event) {
  const target = event.target.closest('button');
  if (target?.dataset.editDeployment) return openDeploymentEditor(target.dataset.editDeployment);
  if (target?.dataset.closeDeploymentEditor !== undefined) {
    editingId = '';
    editingSnapshot = '';
    byId('deploymentEditDialog').close();
  }
}

export function bindDeploymentEditor(signal) {
  document.addEventListener('click', click, { signal });
  byId('deploymentEditForm').addEventListener('submit', save, { signal });
  byId('editDeploymentThinking')?.addEventListener('change', syncThinkingToParamsJson, { signal });
  byId('editDeploymentProvider').addEventListener('change', () => {
    renderProviderState();
    byId('editDeploymentModel').value = '';
    editModelCombo?.refresh();
    const pid = byId('editDeploymentProvider').value;
    if (pid) void refreshProviderModels(pid).then(() => editModelCombo?.refresh()).catch(() => {});
    byId('editDeploymentModel').focus();
  }, { signal });
}
