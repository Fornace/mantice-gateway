import { providerPresets, buildCredential } from './provider-presets.js';

const GENERIC_AUTH = new Set([
  'none', 'bearer', 'anthropic_key', 'gemini_key', 'elevenlabs_key', 'fal_key',
]);

export function accountFor(provider) {
  return (globalThis.MANTICE_PLUGINS || []).map(plugin => plugin.providerAccount?.(provider)).find(Boolean);
}

export function inferPreset(provider) {
  const account = accountFor(provider);
  if (account?.preset) return account.preset;
  const endpoint = url => String(url || '').replace(/\/+$/, '');
  return providerPresets().find(preset => preset.kind === provider.kind
    && preset.protocol === provider.protocol
    && endpoint(preset.base_url) === endpoint(provider.base_url))?.slug || null;
}

export function newAccountId(preset) {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  return `${preset.slug}-${Array.from(bytes, byte => byte.toString(16).padStart(2, '0')).join('')}`;
}

export function genericCredentialEditable(provider) {
  if (accountFor(provider)) return false;
  if (typeof provider.credential_editable === 'boolean') return provider.credential_editable;
  const keys = Object.keys(provider.credential || {});
  const safeShape = keys.every(key => key === 'api_key' || key === 'api_key_env');
  return GENERIC_AUTH.has(provider.auth_kind) && safeShape && provider.kind !== 'bedrock';
}

export function credentialValid(state) {
  if (accountFor(state) || !state.credentialEditable
      || (state.mode === 'edit' && !state.credentialDirty && !state.workspaceDirty)) return true;
  if (state.auth_kind === 'none') return true;
  if (state.mode === 'edit' && state.workspaceDirty && !state.credentialDirty) return !!state.workspace.trim();
  return state.credMode === 'env' ? !!state.envName.trim() : !!state.pasted.trim();
}

export function providerPayload(state, probe = false) {
  if (!Number.isSafeInteger(state.timeout_ms) || state.timeout_ms < 0) {
    throw new Error('Generation timeout must be a nonnegative integer; use 0 for unlimited.');
  }
  const payload = {
    id: state.id, name: state.name || state.id, kind: state.kind, protocol: state.protocol,
    base_url: state.base_url, auth_kind: state.auth_kind,
    timeout_ms: probe ? Math.min(state.timeout_ms || 30000, 30000) : state.timeout_ms,
    enabled: probe ? true : state.enabled,
  };
  if (state.plugin_id) payload.plugin_id = state.plugin_id;
  if (state.mode === 'add') {
    payload.credential = accountFor(state) || state.auth_kind === 'none' ? {} : buildCredential({
      authKind: state.auth_kind, credMode: state.credMode, envName: state.envName,
      pasted: state.pasted, workspace: state.workspace,
    });
  } else if (state.credentialEditable && (state.credentialDirty || state.workspaceDirty)) {
    payload.credential = state.auth_kind === 'none' ? {} : buildCredential({
      authKind: state.auth_kind, credMode: state.credMode, envName: state.envName, pasted: state.pasted,
      workspace: state.workspace, keepKey: !state.credentialDirty,
    });
  }
  return payload;
}

export function selectOptions(values, current, escapeHtml) {
  const options = values.includes(current) ? values : [current, ...values];
  return options.map(value => {
    const safe = escapeHtml(value);
    return `<option value="${safe}" ${value === current ? 'selected' : ''}>${safe}</option>`;
  }).join('');
}
