/* Composer HTML rendering. Pure functions over the draft state object;
   event wiring and persistence live in providers.js. */
import { providerPresets, suggestEnvName } from './provider-presets.js';
import { selectOptions, accountFor } from './provider-editor.js';
import { iconSvg } from '../shared/icons.js';

export function pickHtml(state, escapeHtml) {
  const tiles = providerPresets().map(p => `
    <button type="button" class="preset-tile" data-pick="${p.slug}">
      <span class="preset-name">${escapeHtml(p.name)}</span>
      <span class="preset-url">${escapeHtml(p.base_url)}</span>
      <span class="preset-blurb">${escapeHtml(p.blurb || '')}</span>
    </button>`).join('');
  return `
    <header class="composer-head"><h2 id="providerComposerTitle">Add a provider</h2><button type="button" class="icon-button" data-close aria-label="Close provider editor">${iconSvg('x')}</button></header>
    <div class="composer-body">
      <p class="composer-hint">Choose a provider.</p>
      <div class="preset-grid">${tiles}<button type="button" class="preset-tile custom" data-pick=""><span class="preset-name">Custom</span><span class="preset-url">Any OpenAI-compatible endpoint</span><span class="preset-blurb">Configure every field yourself.</span></button></div>
    </div>`;
}

export function credentialFields(state, escapeHtml) {
  if (!state.credentialEditable) return '<p class="composer-hint" id="managedCredentialHelp" role="note">Credentials are managed by this provider’s specialized authentication flow. This editor preserves them unchanged.</p>';
  const pasteValue = state.pasted || '';
  const hint = state.credMode === 'env'
    ? `<small>Resolved from the gateway environment at request time. Set it once: <code>export ${escapeHtml(state.envName || 'VAR')}='…'</code></small>`
    : `<small class="warn">Stored inline in the database. An env-var reference is safer.</small>`;
  const envHtml = state.credMode === 'env'
    ? `<input id="f-env" value="${escapeHtml(state.envName)}" placeholder="${escapeHtml(suggestEnvName(state.id, state.auth_kind))}">${hint}`
    : `<input id="f-paste" type="password" value="${escapeHtml(pasteValue)}" placeholder="Paste key">${hint}`;
  const workspaceHtml = state.auth_kind === 'anthropic_key'
    ? `<label class="composer-field">Workspace ID<input id="f-workspace" value="${escapeHtml(state.workspace || '')}" placeholder="wrkspc_…"><small>Only for keys not scoped to a workspace.</small></label>`
    : '';
  return `
    <div class="composer-cred">
      <div class="seg" aria-label="Credential source"><button type="button" id="cred-env" aria-pressed="${state.credMode === 'env'}" class="${state.credMode === 'env' ? 'active' : ''}">Env var</button><button type="button" id="cred-paste" aria-pressed="${state.credMode === 'paste'}" class="${state.credMode === 'paste' ? 'active' : ''}">Paste key</button></div>
      ${envHtml}
      ${workspaceHtml}
    </div>`;
}

export function probeHtml(probe, escapeHtml) {
  if (!probe) return '';
  if (probe.state === 'loading') return '<div class="probe running" role="status" aria-live="polite"><span class="dot live"></span>Verifying credentials…</div>';
  if (probe.state === 'fail') return `<div class="probe bad" role="alert"><span class="dot bad"></span>${escapeHtml(probe.error)}</div>`;
  const sample = (probe.sample || []).slice(0, 3).map(m => `<span class="probe-chip">${escapeHtml(m)}</span>`).join('');
  return `<div class="probe ok" role="status"><span class="dot live"></span>Connected · ${probe.count} models${sample ? `<div class="probe-sample">${sample}</div>` : ''}</div>`;
}

export function discoveryHtml(state, escapeHtml) {
  if (state.discoveryLoading) return '<div class="probe running" role="status" aria-live="polite">Loading models…</div>';
  if (state.discoveryError) return `<div class="probe bad" role="alert">Discovery failed: ${escapeHtml(state.discoveryError)}</div>`;
  if (state.discoveryEmpty) return '<div class="probe ok" role="status">Discovery returned no models. Previous inventory was cleared.</div>';
  const models = state.discovered.length ? state.discovered : (state.probe?.sample || []);
  if (!models.length) return '';
  const chips = models.slice(0, 60).map(m => `<button type="button" class="model-chip ${state.selected.has(m) ? 'selected' : ''}" aria-pressed="${state.selected.has(m)}" data-model="${escapeHtml(m)}">${escapeHtml(m)}</button>`).join('');
  const n = state.selected.size;
  return `<div class="discovery"><div class="discovery-head"><span>Select models to route</span><button type="button" class="primary small" data-import ${!n || state.busy ? 'disabled' : ''}>Add ${n || ''} to routing</button></div><div class="model-chips">${chips}</div></div>`;
}

export function formHtml(state, escapeHtml) {
  const editing = state.mode === 'edit';
  const subscription = accountFor(state);
  const custom = !state.presetSlug;
  const credHtml = subscription || (state.auth_kind === 'none' && state.credentialEditable)
    ? '' : credentialFields(state, escapeHtml);
  const connectLabel = subscription ? escapeHtml(subscription.label) : '';
  const authHtml = subscription
    ? state.saved
      ? '<div data-provider-oauth class="composer-field"></div>'
      : `<div class="composer-field"><button type="button" class="primary" data-connect ${state.busy ? 'disabled' : ''}>${state.busy ? 'Saving…' : connectLabel}</button><small>Account not connected. Connecting saves this provider.</small></div>`
    : credHtml;
  const idHtml = `<label class="composer-field">Account ID <small id="providerIdHelp">Permanent routing identity</small><input id="f-id" value="${escapeHtml(state.id)}" placeholder="my-provider" ${editing || !custom ? 'readonly aria-describedby="providerIdHelp"' : ''}></label>`;
  const plumbingHtml = custom ? `
    <div class="composer-row">
      <label class="composer-field">Kind<select id="f-kind">${selectOptions(['openai', 'anthropic', 'gemini', 'elevenlabs', 'cartesia', 'bedrock'], state.kind, escapeHtml)}</select></label>
      <label class="composer-field">Protocol<select id="f-protocol">${selectOptions(['openai', 'anthropic', 'gemini', ...(globalThis.MANTICE_PLUGINS || []).flatMap(plugin => plugin.providerProtocols || [])], state.protocol, escapeHtml)}</select></label>
    </div>
    <label class="composer-field">Auth<select id="f-auth" ${state.credentialEditable ? '' : 'disabled aria-describedby="managedCredentialHelp"'}>${selectOptions(['bearer', 'anthropic_key', 'gemini_key', 'elevenlabs_key', 'fal_key', 'oauth2_refresh', 'none'], state.auth_kind, escapeHtml)}</select></label>` : '';
  return `
    <header class="composer-head">
      <h2 id="providerComposerTitle">${editing ? 'Edit provider' : 'Add provider'}</h2>
      <button type="button" class="icon-button" data-close aria-label="Close provider editor">${iconSvg('x')}</button>
    </header>
    <div class="composer-body">
      <label class="composer-field">Display name<input id="f-name" value="${escapeHtml(state.name)}" placeholder="Provider name"></label>
      ${custom ? idHtml : ''}
      ${authHtml}
      ${probeHtml(state.probe, escapeHtml)}
      <label class="composer-toggle"><span>Routing enabled</span><span class="toggle"><input id="f-enabled" type="checkbox" ${state.enabled ? 'checked' : ''}><span></span></span></label>
      <details class="composer-advanced">
        <summary>Endpoint and timing</summary>
        ${custom ? '' : idHtml}
        <label class="composer-field">Base URL<input id="f-base" value="${escapeHtml(state.base_url)}" placeholder="https://api.example.com/v1"></label>
        ${plumbingHtml}
        <label class="composer-field">Generation timeout (ms)<input id="f-timeout" type="number" min="0" step="1000" value="${state.timeout_ms}"><small>0 for unlimited.</small></label>
      </details>
      <div data-provider-discovery>${discoveryHtml(state, escapeHtml)}</div>
    </div>
    <footer class="composer-foot">
      ${subscription ? '' : `<button type="button" class="secondary" data-verify ${state.busy ? 'disabled' : ''}>Verify</button>`}
      <button type="button" class="${subscription && !state.saved ? 'secondary' : 'primary'}" data-save ${state.busy ? 'disabled' : ''}>${state.busy ? 'Saving…' : editing ? 'Save changes' : 'Save provider'}</button>
    </footer>`;
}
