import { iconSvg } from './icons.js';

// The account switch is independent of any individual destination's switch.
export function providerToggle(provider, disabled = false) {
  const control = document.createElement('button');
  control.type = 'button';
  control.className = 'provider-toggle';
  control.dataset.toggleProvider = provider.id;
  control.setAttribute('role', 'switch');
  control.setAttribute('aria-checked', String(provider.enabled));
  control.setAttribute('aria-label', `Provider enabled: ${provider.name || provider.id}`);
  control.title = `${provider.enabled ? 'Disable' : 'Enable'} ${provider.name || provider.id} across all routes`;
  control.disabled = disabled;
  control.innerHTML = iconSvg('power');
  const label = document.createElement('span');
  label.textContent = provider.enabled ? 'Enabled' : 'Disabled';
  control.append(label);
  return control;
}

export async function setProviderEnabled(api, id, enabled) {
  return api(`/admin/providers/${encodeURIComponent(id)}`, {
    method: 'PATCH',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ enabled }),
  });
}
