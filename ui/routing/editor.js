import { api, byId, toast } from './dom.js';
import { iconSvg } from '../shared/icons.js';
import { confirmAction } from '../shared/confirm.js';
import { findDraftDeployment, moveDeploymentPriority, moveDeploymentToGroup, moveFallback, parseMove } from './moves.js';
import {
  state, currentConfig, selectedRoute, selectedGroup,
  setSelectedRoute, markDirty, emit,
} from './store.js';
import { requestRoutingSave } from './publish.js';
import { updateGroup } from './mutations.js';
import { normalizeGroupPriorities } from './priorities.js';
import { setThinkingEffort, setGrokTierByEffort } from './reasoning.js';
import {
  addDeployment, closeDeploymentDialog, refreshDeploymentModels, refreshPositionNote,
  showDeploymentDialog, updateDeploymentModels,
} from './destinations.js';
import { cachedProviderModels, fillModelSelect, refreshModelSelect } from './model-catalog.js';
import { openProviderSwitch } from './provider-switch.js';
import {
  applyModelVersion, modelUpgradePlan, upgradePrompt,
} from './model-version.js';
import { showCircuitDetails, handleFixCredential, handleResetQuota, handleCheckRoute, bindErrorDialog } from './error-dialog.js';

export function setDeploymentThinking(id, value) {
  const deployment = findDraftDeployment(id);
  if (!deployment || state.recovering) return;
  if (setGrokTierByEffort(deployment, value)) {
    markDirty();
    toast(`${deployment.upstream_model} now carries thinking ${value}.`);
    return;
  }
  if (setThinkingEffort(deployment, value)) markDirty();
}

export function setDeploymentProvider(id, value) {
  const deployment = findDraftDeployment(id);
  if (!deployment || state.recovering || !value || value === deployment.provider_id) return;
  // Keep the published pair intact until the model has been confirmed.
  emit('render');
  openProviderSwitch(id, value);
}

export function setDeploymentModel(id, value) {
  const deployment = findDraftDeployment(id);
  const model = String(value || '').trim();
  if (!deployment || state.recovering || !model || model === deployment.upstream_model) return;
  const plan = modelUpgradePlan(state.draft, id, model);
  if (plan) {
    confirmAction(upgradePrompt(plan), { title: 'Apply model change', confirmLabel: 'Apply to all', danger: false }).then(ok => {
      if (ok) {
        for (const item of plan.compatible) {
          const original = item.deployment.upstream_model;
          applyModelVersion(item.deployment, item.model);
          if (item.deployment.upstream_model !== original) {
            const card = state.modelCards.get(item.deployment.id);
            if (card) state.modelCards.set(item.deployment.id, {
              ...card, upstream_model: item.deployment.upstream_model,
            });
          }
        }
        toast(`${model} applied to ${plan.compatible.length} compatible destinations.`);
      } else {
        applyModelVersion(deployment, model);
      }
      markDirty();
    });
    return;
  }
  const original = deployment.upstream_model;
  applyModelVersion(deployment, model);
  if (deployment.upstream_model !== original) {
    const card = state.modelCards.get(id);
    if (card) {
      state.modelCards.set(id, { ...card, upstream_model: deployment.upstream_model });
    }
  }
  markDirty();
}

export function setRouteAutoOptimize(enabled) {
  const group = selectedGroup();
  if (!group || state.recovering || group.auto_optimize === enabled) return;
  group.auto_optimize = enabled;
  markDirty();
}

export function setRouteEnabled(enabled) {
  const group = selectedGroup();
  if (!group || state.recovering || group.enabled === enabled) return;
  try {
    updateGroup(state.draft, group.name, { ...group, enabled });
  } catch (error) {
    toast(error.message);
    emit('render');
    return;
  }
  markDirty();
}

function setAutoVersionBump(enabled) {
  if (state.recovering || !state.draft || state.draft.auto_version_bump === enabled) return;
  state.draft.auto_version_bump = enabled;
  markDirty();
}

export function applyRouteSuggestion(id) {
  const suggestion = state.routeSuggestions.get(id);
  const deployment = suggestion ? findDraftDeployment(suggestion.deploymentId) : null;
  if (!suggestion || !deployment || state.recovering) return;
  deployment.model_group = suggestion.group;
  deployment.priority = suggestion.targetPriority;
  state.routeSuggestions.delete(id);
  markDirty();
  toast(`Moved ${deployment.upstream_model} to priority ${suggestion.targetPriority}.`);
}

function selectRoute(name) {
  setSelectedRoute(name);
}

function addFallback() {
  if (state.recovering) return;
  const route = selectedRoute();
  const value = byId('newFallback')?.value;
  if (!route || !value) return;
  state.draft.fallbacks[route.target] ||= [];
  if (!state.draft.fallbacks[route.target].includes(value)) {
    state.draft.fallbacks[route.target].push(value);
    markDirty();
  }
}

function deleteFallback(index) {
  if (state.recovering) return;
  const route = selectedRoute();
  const chain = route ? state.draft?.fallbacks?.[route.target] : null;
  if (!chain?.[index]) return;
  chain.splice(index, 1);
  markDirty();
}

function toggleDeployment(id) {
  if (state.recovering) return;
  const deployment = findDraftDeployment(id);
  if (!deployment) return;
  deployment.enabled = !deployment.enabled;
  markDirty();
}

async function deleteDeployment(id) {
  if (state.recovering) return;
  const deployment = findDraftDeployment(id);
  if (!deployment) return;
  if (!await confirmAction(`Delete ${id} from live routing?`, { title: `Delete ${id}?` })) return;
  const group = deployment.model_group;
  state.draft.deployments = state.draft.deployments.filter(item => item.id !== id);
  if (state.selectedDeployment === id) state.selectedDeployment = null;
  normalizeGroupPriorities(state.draft, group);
  markDirty();
}

function inspectEvent(sequence) {
  const numeric = Number(sequence);
  state.selectedEvent = Number.isFinite(numeric) ? numeric : sequence;
  emit('render');
}

function inspectDeployment(id) {
  state.selectedDeployment = id;
  emit('render');
}

function handleClick(event) {
  if (event.target.closest('select, input, label, .fs-wrap, .fs-popover')) return;
  const target = event.target.closest('button, [data-inspect-deployment]');
  if (!target) return;
  if (target.dataset.selectRoute) return selectRoute(target.dataset.selectRoute);
  if (target.id === 'addDeploymentButton') return showDeploymentDialog();
  if (target.id === 'closeDeploymentDialog' || target.id === 'cancelDeploymentDialog') return closeDeploymentDialog();
  if (target.dataset.insertTier) {
    const [group, index] = parseMove(target.dataset.insertTier);
    return showDeploymentDialog({ group, mode: 'tier', value: index });
  }
  if (target.dataset.insertInto) {
    const [group, priority] = parseMove(target.dataset.insertInto);
    return showDeploymentDialog({ group, mode: 'join', value: priority });
  }
  if (target.id === 'addFallback') return addFallback();
  if (target.dataset.refreshModel) {
    const select = target.closest('[data-deployment-card]')?.querySelector('select[data-model]');
    return refreshInlineModelPicker(select, target);
  }
  if (target.dataset.applySuggestion) return applyRouteSuggestion(target.dataset.applySuggestion);
  if (target.dataset.resetQuota) return handleResetQuota(target.dataset.resetQuota);
  if (target.dataset.circuitDetails) return showCircuitDetails(target.dataset.circuitDetails);
  if (target.dataset.checkRoute) return handleCheckRoute(target.dataset.checkRoute);
  if (target.dataset.fixCredential) return handleFixCredential(target.dataset.fixCredential);
  if (target.dataset.toggleDeployment) return toggleDeployment(target.dataset.toggleDeployment);
  if (target.dataset.deleteDeployment) return deleteDeployment(target.dataset.deleteDeployment);
  if (target.dataset.movePriority) {
    const [id, direction] = parseMove(target.dataset.movePriority);
    return moveDeploymentPriority(id, direction);
  }
  if (target.dataset.moveFallback) {
    const [index, direction] = parseMove(target.dataset.moveFallback);
    return moveFallback(Number(index), direction);
  }
  if (target.dataset.deleteFallback) return deleteFallback(Number(target.dataset.deleteFallback));
  if (target.dataset.selectEvent) return inspectEvent(target.dataset.selectEvent);
  if (target.dataset.inspectDeployment) return inspectDeployment(target.dataset.inspectDeployment);
}

function handleChange(event) {
  const node = event.target;
  if (node.id === 'autoOptimizeHierarchy') return setRouteAutoOptimize(node.checked);
  if (node.id === 'routeEnabled') return setRouteEnabled(node.checked);
  if (node.id === 'autoVersionBump') return setAutoVersionBump(node.checked);
  if (node.id === 'deploymentPosition') return refreshPositionNote();
  if (node.dataset.think !== undefined) return setDeploymentThinking(node.dataset.think, node.value);
  if (node.dataset.provider !== undefined) {
    const selected = node.value;
    node.value = findDraftDeployment(node.dataset.provider)?.provider_id || selected;
    return setDeploymentProvider(node.dataset.provider, selected);
  }
  if (node.dataset.model !== undefined) return setDeploymentModel(node.dataset.model, node.value);
  if (node.dataset.moveGroup !== undefined) {
    return moveDeploymentToGroup(node.dataset.moveGroup, node.value);
  }
  if (!node.matches('[data-weight]') || state.recovering) return;
  const deployment = findDraftDeployment(node.dataset.weight);
  if (!deployment) return;
  const weight = Number(node.value);
  if (weight === Number(deployment.weight)) return;
  deployment.weight = weight;
  markDirty();
}

function handleKeyboard(event) {
  if (event.target.dataset.inspectDeployment && (event.key === 'Enter' || event.key === ' ')) {
    event.preventDefault();
    inspectDeployment(event.target.dataset.inspectDeployment);
    return;
  }
  const deployment = event.target.dataset.dragDeployment;
  if (deployment && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
    event.preventDefault();
    moveDeploymentPriority(deployment, event.key === 'ArrowUp' ? -1 : 1);
  }
  const fallback = event.target.dataset.dragFallback;
  if (fallback !== undefined && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
    event.preventDefault();
    moveFallback(Number(fallback), event.key === 'ArrowUp' ? -1 : 1);
  }
}

async function refreshInlineModelPicker(select, button) {
  const id = select?.dataset?.model;
  const deployment = id ? findDraftDeployment(id) : null;
  if (!deployment || select.dataset.refreshing === 'true') return;
  select.dataset.refreshing = 'true';
  if (button) {
    button.disabled = true;
    button.dataset.busy = 'true';
    button.innerHTML = iconSvg('spinner');
  }
  const result = await refreshModelSelect(select, deployment.provider_id);
  if (result.ok) {
    try {
      const cards = await api('/admin/model-cards');
      if (!Array.isArray(cards?.data)) throw new Error('Invalid model-card response');
      state.modelCards = new Map(cards.data.map(row => [row.deployment_id, row]));
      emit('render');
    } catch (error) {
      result.ok = false;
      result.error = `Models refreshed but thinking controls could not refresh: ${error.message}`;
    }
  }
  // Other cards can share this provider. Update each picker without changing
  // any deployment's selected model or publishing routing.
  if (result.ok) {
    for (const picker of document.querySelectorAll('select[data-model]')) {
      const item = findDraftDeployment(picker.dataset.model);
      if (item?.provider_id === deployment.provider_id) {
        fillModelSelect(picker, item.provider_id, item.upstream_model);
      }
    }
  }
  if (button) {
    button.disabled = state.recovering;
    delete button.dataset.busy;
    button.innerHTML = iconSvg('rotate');
  }
  delete select.dataset.refreshing;
  if (result.ok) {
    const count = cachedProviderModels(deployment.provider_id).length;
    toast(`${count} ${count === 1 ? 'model' : 'models'} refreshed from ${deployment.provider_id}.`);
  } else {
    toast(`Could not refresh models from ${deployment.provider_id}: ${result.error}`);
  }
}

export function bindEditor(signal) {
  bindErrorDialog(signal);
  document.addEventListener('click', handleClick, { signal });
  document.addEventListener('change', handleChange, { signal });
  document.addEventListener('keydown', handleKeyboard, { signal });
  document.addEventListener('mantice:save-requested', requestRoutingSave, { signal });
  byId('deploymentForm').addEventListener('submit', addDeployment, { signal });
  byId('deploymentProvider').addEventListener('change', () => {
    updateDeploymentModels();
    void refreshDeploymentModels();
  }, { signal });
  byId('deploymentModel').addEventListener('pointerdown', refreshDeploymentModels, { signal });
  byId('deploymentModel').addEventListener('focus', refreshDeploymentModels, { signal });
  window.addEventListener('beforeunload', event => {
    if (!state.dirty && !state.saving) return;
    event.preventDefault();
    event.returnValue = '';
  }, { signal });
}
