import { api, toast, notice } from './dom.js';
import { state, emit, restoreRoutingSnapshot } from './store.js';
import { providerToggle, setProviderEnabled } from '../shared/provider-toggle.js';
import { syncFilterSelect } from '../shared/filter-select.js';

async function toggleProvider(event, signal) {
  const control = event.target.closest('[data-toggle-provider]');
  if (!control || control.disabled || state.recovering) return;
  if (state.dirty || state.saving) return toast('Wait for the routing save to finish.');
  const provider = state.draft?.providers.find(item => item.id === control.dataset.toggleProvider);
  if (!provider) return;
  state.recovering = true;
  emit('render');
  let saved = false;
  let refreshed = false;
  try {
    await setProviderEnabled(api, provider.id, !provider.enabled);
    saved = true;
    if (signal.aborted) return;
    const [routing, providers] = await Promise.all([api('/admin/routing'), api('/admin/providers')]);
    if (signal.aborted) return;
    restoreRoutingSnapshot(routing);
    state.providers = new Map(providers.data.map(item => [item.id, item]));
    refreshed = true;
    notice('');
  } catch (error) {
    if (signal.aborted) return;
    const message = saved
      ? `Provider saved; refresh failed. Reload this page before editing: ${error.message}`
      : `Provider change failed: ${error.message}`;
    notice(message);
    toast(message);
  } finally {
    if (!signal.aborted) {
      state.recovering = saved && !refreshed;
      emit('render');
    }
  }
}

export function bindProviderControls(signal) {
  document.addEventListener('click', event => toggleProvider(event, signal), { signal });
  signal.addEventListener('abort', () => { state.recovering = false; }, { once: true });
  // Open dialogs survive routing renders. Keep their account controls current.
  document.addEventListener('mantice:render', () => {
    for (const select of document.querySelectorAll('dialog[open] #deploymentProvider, dialog[open] #editDeploymentProvider')) {
      for (const option of select.options) {
        const provider = state.draft?.providers.find(item => item.id === option.value);
        if (provider) option.textContent = `${provider.name || provider.id}${provider.enabled ? '' : ' (disabled)'}`;
      }
      syncFilterSelect(select);
    }
    for (const control of document.querySelectorAll('dialog[open] [data-toggle-provider]')) {
      const provider = state.draft?.providers.find(item => item.id === control.dataset.toggleProvider);
      if (provider) control.replaceWith(providerToggle(provider, state.recovering));
    }
  }, { signal });
}
