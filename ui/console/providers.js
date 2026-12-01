/* Provider composer for adding, verifying, editing, and deleting provider
   accounts, plus importing discovered models into the routing registry. */
import {
  defaultPreset, slugify, suggestEnvName, readCredential, findPreset,
} from './provider-presets.js';
import {
  genericCredentialEditable, inferPreset, newAccountId, accountFor,
  credentialValid, providerPayload,
} from './provider-editor.js';
import { formHtml, pickHtml, discoveryHtml } from './provider-form.js';
import { confirmAction } from '../shared/confirm.js';

let drawer = null;
let backdrop = null;
let api = null;
let refresh = null;
let toast = null;
let escapeHtml = null;
let priorFocus = null;
let auth = null;
let epoch = 0;
let discoveryRevision = 0;
const state = { step: 'pick', busy: false };

export function routingModeForKind(kind) {
  return ['elevenlabs', 'cartesia'].includes(kind) ? 'audio' : 'chat';
}

function el(html) {
  const template = document.createElement('template');
  template.innerHTML = html.trim();
  return template.content.firstElementChild;
}

function ensureDrawer() {
  if (drawer) return;
  backdrop = el('<div class="composer-backdrop" hidden></div>');
  drawer = el('<aside class="composer" role="dialog" aria-modal="true" aria-labelledby="providerComposerTitle" hidden></aside>');
  document.body.append(backdrop, drawer);
  backdrop.addEventListener('click', close);
  document.addEventListener('keydown', escapeClose);
}

function escapeClose(event) {
  if (event.key === 'Escape' && drawer && !drawer.hidden && !document.querySelector('dialog[open]')) close();
}

export function mountProviders(deps) {
  api = deps.api;
  refresh = deps.refresh;
  toast = deps.toast;
  escapeHtml = deps.escapeHtml;
  auth = (globalThis.MANTICE_PLUGINS || []).map(plugin => plugin.createProviderAuth?.({ request: api, notify: toast, onStatus: accountStatus })).filter(Boolean);
  return { openAdd, openEdit, deleteProvider, close, cleanup };
}

export function cleanup() {
  close();
  document.removeEventListener('keydown', escapeClose);
  if (drawer) { drawer.remove(); drawer = null; }
  if (backdrop) { backdrop.remove(); backdrop = null; }
}

function open() {
  ensureDrawer();
  priorFocus = document.activeElement;
  drawer.hidden = false;
  backdrop.hidden = false;
  requestAnimationFrame(() => drawer.classList.add('open'));
}

function focusDrawer() {
  requestAnimationFrame(() => drawer?.querySelector('[data-pick], #f-name, [data-close]')?.focus());
}

export function close() {
  if (!drawer) return;
  epoch++;
  discoveryRevision++;
  auth?.forEach(controller => controller.destroy());
  drawer.classList.remove('open');
  backdrop && (backdrop.hidden = true);
  drawer.hidden = true;
  priorFocus?.focus?.(); priorFocus = null;
  Object.assign(state, { step: 'pick', busy: false, probe: null, discovered: [], selected: new Set(), saved: false, discoveryEmpty: false, discoveryError: null });
}

export function openAdd() {
  epoch++; auth?.forEach(controller => controller.destroy());
  Object.assign(state, {
    step: 'pick', mode: 'add', presetSlug: null, id: '', name: '',
    kind: 'openai', plugin_id: null, protocol: 'openai', base_url: '', auth_kind: 'bearer',
    timeout_ms: 0, enabled: true, credMode: 'env', envName: '', pasted: '',
    workspace: '', workspaceDirty: false,
    credentialEditable: true, credentialDirty: true,
    probe: null, discovered: [], selected: new Set(), saved: false,
    discoveryLoading: false, discoveryEmpty: false, discoveryError: null, authReady: false, authDiscoveryKey: null,
  });
  open(); paint(); focusDrawer();
}

export function openEdit(provider, { focusCredential = false } = {}) {
  epoch++; auth?.forEach(controller => controller.destroy());
  const credential = provider.credential || {};
  const cred = readCredential(provider.auth_kind, credential);
  Object.assign(state, {
    step: 'form', mode: 'edit', presetSlug: inferPreset(provider),
    id: provider.id, name: provider.name, kind: provider.kind, plugin_id: provider.plugin_id,
    protocol: provider.protocol, base_url: provider.base_url,
    auth_kind: provider.auth_kind, timeout_ms: provider.timeout_ms,
    enabled: provider.enabled, credMode: cred.credMode, envName: cred.envName,
    pasted: cred.pasted, workspace: cred.workspace || '', workspaceDirty: false,
    credentialEditable: genericCredentialEditable(provider), credentialDirty: false,
    probe: null, discovered: [], selected: new Set(), saved: true,
    discoveryLoading: false, discoveryEmpty: false, discoveryError: null, authReady: provider.credential_configured === true, authDiscoveryKey: null,
  });
  open(); paint(); focusDrawer();
  if (focusCredential) requestAnimationFrame(() => (document.getElementById('f-paste') || document.getElementById('f-env'))?.focus());
  // Saved providers show their live catalogue immediately; the editor is
  // where operators look for the models a subscription offers.
  discoverSaved();
}

export async function deleteProvider(provider) {
  if (!await confirmAction(`Delete provider "${provider.name}" (${provider.id})? Its deployments and any groups left without a destination are removed too.`, { title: `Delete ${provider.name}?` })) return;
  try {
    await api(`/admin/providers/${encodeURIComponent(provider.id)}`, { method: 'DELETE' });
    toast(`${provider.name} removed.`);
    await refresh(false);
  } catch (error) {
    toast(error.message);
  }
}

function pick(slug) {
  const preset = slug ? findPreset(slug) : defaultPreset();
  const id = slug ? newAccountId(preset) : '';
  Object.assign(state, {
    step: 'form', presetSlug: slug || null, name: preset.name,
    kind: preset.kind, plugin_id: preset.plugin_id, protocol: preset.protocol, base_url: preset.base_url,
    auth_kind: preset.auth_kind, id,
    envName: suggestEnvName(id, preset.auth_kind),
    credMode: 'env', pasted: '', workspace: '', workspaceDirty: false,
    credentialEditable: !accountFor(preset), credentialDirty: true,
    probe: null, discovered: [], selected: new Set(), saved: false,
    discoveryLoading: false, discoveryEmpty: false, discoveryError: null, authReady: false, authDiscoveryKey: null,
  });
  paint();
}

async function verify() {
  if (state.busy) return;
  const opened = epoch, id = state.id;
  const currentEditor = () => opened === epoch && id === state.id;
  if (!state.base_url || !credentialValid(state)) { toast('Add a base URL and credential first.'); return; }
  state.busy = true;
  state.probe = { state: 'loading' };
  paint();
  try {
    const path = state.mode === 'edit'
      ? `/admin/providers/${encodeURIComponent(state.id)}/probe` : '/admin/providers/probe';
    const result = await api(path, {
      method: 'POST', headers: { 'content-type': 'application/json' },
      body: JSON.stringify(providerPayload(state, true)),
    });
    if (!currentEditor()) return;
    state.probe = result.ok
      ? { state: 'ok', count: result.count, sample: result.sample || [], models: result.sample || [] }
      : { state: 'fail', error: result.error || 'Verification failed.' };
    if (result.ok) await discoverSaved();
  } catch (error) {
    if (currentEditor()) state.probe = { state: 'fail', error: error.message };
  } finally {
    if (currentEditor()) { state.busy = false; paint(); }
  }
}

function paintDiscovery() {
  const mount = drawer?.querySelector('[data-provider-discovery]');
  if (mount) { mount.innerHTML = discoveryHtml(state, escapeHtml); wireDiscovery(mount); }
}

function accountStatus({ ready, revision }, providerId) {
  if (state.id !== providerId || !state.saved) return;
  state.authReady = ready;
  const key = ready ? `${providerId}:${revision || 'connected'}` : null;
  if (key && key !== state.authDiscoveryKey) {
    state.authDiscoveryKey = key;
    discoverSaved();
  } else if (!ready) {
    discoveryRevision++;
    state.authDiscoveryKey = null; state.discoveryLoading = false;
    state.discovered = []; state.selected = new Set();
    state.discoveryEmpty = false; state.discoveryError = null;
    paintDiscovery();
  }
}

async function discoverSaved() {
  if (!state.saved || (accountFor(state) && !state.authReady)) return;
  const opened = epoch, ticket = ++discoveryRevision, id = state.id;
  state.discoveryLoading = true; state.discoveryError = null; paintDiscovery();
  try {
    const result = await api(`/admin/providers/${encodeURIComponent(id)}/discover`, { method: 'POST' });
    if (opened !== epoch || ticket !== discoveryRevision) return;
    if (!Array.isArray(result.models)) throw new Error('Discovery returned an invalid model inventory.');
    state.discovered = result.models;
    state.selected = new Set(state.discovered.slice(0, 5));
    state.discoveryEmpty = state.discovered.length === 0;
  } catch (error) {
    if (opened !== epoch || ticket !== discoveryRevision) return;
    state.discoveryError = error.message;
  } finally {
    if (opened === epoch && ticket === discoveryRevision) {
      state.discoveryLoading = false; paintDiscovery();
    }
  }
}

async function save() {
  if (state.busy) return false;
  if (!state.id || !state.base_url) { toast('Provider ID and base URL are required.'); return false; }
  if (!credentialValid(state)) { toast('Add a credential before saving.'); return false; }
  const opened = epoch, id = state.id;
  state.busy = true; paint();
  try {
    // OAuth owns credentials and auth kind, including changes made while this
    // editor stays open. Read the current kind before an identity-bound patch.
    if (state.saved && accountFor(state)) {
      const current = await api('/admin/providers');
      if (opened !== epoch) return false;
      const provider = current.data?.find(item => item.id === id);
      if (!provider) throw new Error('This provider no longer exists.');
      state.auth_kind = provider.auth_kind;
    }
    const path = state.mode === 'edit' ? `/admin/providers/${encodeURIComponent(id)}` : '/admin/providers';
    await api(path, {
      method: state.mode === 'edit' ? 'PATCH' : 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(providerPayload(state)),
    });
  } catch (error) {
    toast(error.message);
    if (opened === epoch) { state.busy = false; paint(); }
    return false;
  }
  toast(`${state.name || id} saved.`);
  if (opened !== epoch) return false;
  state.saved = true; state.credentialDirty = false; state.workspaceDirty = false; state.mode = 'edit';
  state.busy = false; paint();
  try { await refresh(false); } catch (error) { toast(`Provider saved. Refresh failed: ${error.message}`); }
  if (opened === epoch && !state.discovered.length) discoverSaved();
  return opened === epoch;
}

async function connect() {
  if (state.busy) return;
  const opened = epoch;
  const account = accountFor(state);
  if (!account) return;
  const popup = account.openWindow?.();
  if (account.openWindow && !popup) { toast('Allow popups, then connect again.'); return; }
  if (!await save() || opened !== epoch) { popup?.close(); return; }
  try { await auth.find(controller => controller.supports(state)).connect(popup); }
  catch (error) { popup?.close(); toast(error.message); }
}

async function importModels() {
  if (state.busy || !state.selected.size) return;
  state.busy = true;
  paint();
  try {
    let routing = await api('/admin/routing');
    const applyToRouting = (r) => {
      const groupNames = new Set(r.model_groups.map(group => group.name));
      const depIds = new Set(r.deployments.map(dep => dep.id));
      const groups = r.model_groups.slice();
      const deployments = r.deployments.slice();
      for (const model of state.selected) {
        if (!groupNames.has(model)) {
          const mode = routingModeForKind(state.kind);
          groups.push({ name: model, mode, enabled: true, public: true, auto_optimize: false });
          groupNames.add(model);
        }
        const depId = `${state.id}:${model}`.slice(0, 80);
        if (!depIds.has(depId)) {
          deployments.push({
            id: depId, provider_id: state.id, model_group: model, upstream_model: model,
            priority: 0, weight: 1, enabled: true, input_cost_per_token: 0, output_cost_per_token: 0, params: {},
          });
          depIds.add(depId);
        }
      }
      return { groups, deployments };
    };
    let { groups, deployments } = applyToRouting(routing);
    try {
      await api('/admin/routing/reset', {
        method: 'POST', headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          if_revision: routing.revision, providers: routing.providers,
          deployments, model_groups: groups, aliases: routing.aliases, fallbacks: routing.fallbacks,
        }),
      });
    } catch (err) {
      if (err.status === 409) {
        routing = await api('/admin/routing');
        const updated = applyToRouting(routing);
        await api('/admin/routing/reset', {
          method: 'POST', headers: { 'content-type': 'application/json' },
          body: JSON.stringify({
            if_revision: routing.revision, providers: routing.providers,
            deployments: updated.deployments, model_groups: updated.groups,
            aliases: routing.aliases, fallbacks: routing.fallbacks,
          }),
        });
      } else {
        throw err;
      }
    }
    toast(`${state.selected.size} model${state.selected.size > 1 ? 's' : ''} added to routing.`);
    await refresh(false);
    close();
  } catch (error) {
    console.error('[providers] Import models error:', error);
    toast(error.message);
  } finally {
    state.busy = false;
    paint();
  }
}

function paint() {
  if (!drawer) return;
  drawer.classList.toggle('busy', state.busy);
  drawer.innerHTML = state.step === 'pick' ? pickHtml(state, escapeHtml) : formHtml(state, escapeHtml);
  drawer.querySelector('[data-close]')?.addEventListener('click', close);
  if (state.step === 'pick') {
    drawer.querySelectorAll('[data-pick]').forEach(node => node.addEventListener('click', () => pick(node.dataset.pick)));
  } else {
    wireForm();
  }
  auth?.forEach(controller => controller.sync(drawer, state));
}

function wireForm() {
  const body = drawer.querySelector('.composer-body');
  const field = id => body.querySelector(`#${id}`);
  const on = (id, ev, fn) => field(id)?.addEventListener(ev, fn);
  on('f-name', 'input', () => state.name = field('f-name').value);
  on('f-id', 'input', () => { state.id = slugify(field('f-id').value); if (state.credMode === 'env' && state.mode === 'add') { state.envName = suggestEnvName(state.id, state.auth_kind); field('f-env') && (field('f-env').value = state.envName); } });
  on('f-base', 'input', () => state.base_url = field('f-base').value.trim());
  on('f-env', 'input', () => { state.envName = field('f-env').value; state.credentialDirty = true; });
  on('f-paste', 'input', () => { state.pasted = field('f-paste').value; state.credentialDirty = true; });
  on('f-workspace', 'input', () => { state.workspace = field('f-workspace').value; state.workspaceDirty = true; });
  on('cred-env', 'click', () => { state.credMode = 'env'; state.credentialDirty = true; paint(); });
  on('cred-paste', 'click', () => { state.credMode = 'paste'; state.credentialDirty = true; paint(); });
  on('f-kind', 'change', () => state.kind = field('f-kind').value);
  on('f-protocol', 'change', () => {
    state.protocol = field('f-protocol').value;
    if (accountFor(state) && state.mode === 'add') {
      state.auth_kind = 'none';
      state.credentialEditable = false;
    } else if (state.mode === 'add') state.credentialEditable = true;
    state.authReady = false; state.authDiscoveryKey = null;
    paint();
  });
  on('f-auth', 'change', () => { state.auth_kind = field('f-auth').value; state.envName = suggestEnvName(state.id, state.auth_kind); state.credentialDirty = true; paint(); });
  on('f-timeout', 'input', () => state.timeout_ms = Number(field('f-timeout').value));
  on('f-enabled', 'change', () => state.enabled = field('f-enabled').checked);
  drawer.querySelector('[data-connect]')?.addEventListener('click', connect);
  drawer.querySelector('[data-verify]')?.addEventListener('click', verify);
  drawer.querySelector('[data-save]')?.addEventListener('click', save);
  wireDiscovery(drawer);
}

function wireDiscovery(mount) {
  mount.querySelector('[data-import]')?.addEventListener('click', importModels);
  mount.querySelectorAll('[data-model]').forEach(chip => chip.addEventListener('click', () => {
    const id = chip.dataset.model;
    state.selected.has(id) ? state.selected.delete(id) : state.selected.add(id);
    chip.classList.toggle('selected');
    chip.setAttribute('aria-pressed', String(state.selected.has(id)));
    const button = mount.querySelector('[data-import]');
    if (button) {
      button.disabled = !state.selected.size || state.busy;
      button.textContent = `Add ${state.selected.size || ''} to routing`;
    }
  }));
}
