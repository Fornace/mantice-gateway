import { iconSvg } from '../shared/icons.js';

const post = value => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(value) });
const node = (tag, text) => Object.assign(document.createElement(tag), { textContent: text });

export function createExternalAuth({ request, notify, onStatus }, typeFor) {
  let dialog;
  let timer;
  let generation = 0;
  let revision = 0;

  function destroy() {
    generation++;
    clearTimeout(timer);
    if (dialog?.open) dialog.close();
    dialog?.remove();
    dialog = null;
  }

  async function connect() {
    const provider = activeProvider;
    const type = provider && typeFor(provider);
    if (!type) return;
    destroy();
    const ticket = generation;
    const current = () => generation === ticket;
    const url = `/admin/plugins/${encodeURIComponent(type.pluginId)}/auth`;
    const identity = { providerId: provider.id, providerType: provider.kind, baseUrl: provider.base_url };
    const modal = document.createElement('dialog');
    modal.className = 'plugin-dialog';
    modal.setAttribute('aria-labelledby', 'pluginAuthTitle');
    const header = node('header', '');
    header.className = 'composer-head';
    const title = node('h2', 'Sign in'); title.id = 'pluginAuthTitle';
    const close = node('button', '');
    close.type = 'button'; close.className = 'icon-button'; close.innerHTML = iconSvg('x');
    close.setAttribute('aria-label', 'Close sign in'); close.addEventListener('click', destroy);
    header.append(title, close);
    const content = node('div', 'Connecting…'); content.className = 'composer-body';
    const status = node('p', ''); status.setAttribute('role', 'status');
    modal.append(header, content, status);
    modal.addEventListener('close', () => { if (current()) destroy(); });
    document.body.append(modal);
    dialog = modal;
    modal.showModal();

    function update(result) {
      if (!current()) return true;
      if (result.status === 'connected') {
        onStatus({ ready: true, revision: result.revision || `local-${++revision}` }, provider.id);
        destroy(); notify('Signed in.'); return true;
      }
      if (['denied', 'expired', 'error'].includes(result.status)) {
        status.textContent = result.message || 'Sign in did not complete.';
        return true;
      }
      return false;
    }

    function link(value, label) {
      const target = new URL(value);
      if (!['https:', 'http:'].includes(target.protocol)) throw new Error('Invalid sign-in URL.');
      const anchor = node('a', label); anchor.href = target.href;
      anchor.target = '_blank'; anchor.rel = 'noopener noreferrer';
      content.append(anchor);
    }

    function callback(fields, flowId) {
      return request(`${url}/callback`, post({ ...identity, flowId, fields }));
    }

    function form(fields, flowId) {
      const form = node('form', '');
      for (const field of fields || []) {
        if (typeof field.name !== 'string' || !field.name) continue;
        const label = node('label', field.label || field.name); label.className = 'composer-field';
        const input = node('input', ''); input.name = field.name;
        input.type = ['password', 'email', 'url'].includes(field.type) ? field.type : 'text';
        input.required = field.required !== false; input.autocomplete = 'off';
        label.append(input); form.append(label);
      }
      const submit = node('button', 'Continue'); submit.className = 'primary'; submit.type = 'submit'; form.append(submit);
      form.addEventListener('submit', async event => {
        event.preventDefault(); submit.disabled = true; status.textContent = '';
        try {
          const result = await callback(Object.fromEntries(new FormData(form)), flowId);
          if (!update(result)) status.textContent = 'Sign in is still pending.';
        } catch (error) { status.textContent = error.message; }
        finally { submit.disabled = false; }
      });
      content.append(form);
    }

    try {
      const flow = await request(`${url}/start`, post(identity));
      if (update(flow)) return;
      content.replaceChildren();
      if (flow.instructions) content.append(node('p', flow.instructions));
      if (flow.mode === 'form') { form(flow.fields, flow.flowId); content.querySelector('input')?.focus(); return; }
      if (flow.mode === 'redirect') link(flow.authorizeUrl, 'Open sign-in page');
      else if (flow.mode === 'device') {
        content.append(node('code', flow.userCode || ''));
        link(flow.verificationUrl, 'Open verification page');
      } else if (flow.mode !== 'native') throw new Error('Unsupported sign-in mode.');
      const query = new URLSearchParams({ providerId: provider.id, flowId: flow.flowId || '' });
      const interval = Math.max(1000, Math.min(30000, 1000 * (Number(flow.pollInterval) || 3)));
      const deadline = Date.now() + 1000 * (Number(flow.expiresIn) || 600);
      const poll = async () => {
        if (!current()) return;
        if (Date.now() >= deadline) { status.textContent = 'Sign in expired.'; return; }
        try {
          if (!update(await request(`${url}/status?${query}`))) timer = setTimeout(poll, interval);
        } catch (error) { if (current()) status.textContent = error.message; }
      };
      timer = setTimeout(poll, interval);
    } catch (error) {
      if (current()) { content.replaceChildren(); status.textContent = error.message; }
    }
  }

  let activeProvider;
  return {
    supports: provider => !!typeFor(provider),
    destroy,
    connect,
    sync(drawer, state) {
      if (!typeFor(state)) { activeProvider = null; return; }
      activeProvider = { id: state.id, kind: state.kind, plugin_id: state.plugin_id, base_url: state.base_url };
      const mount = drawer.querySelector('[data-provider-oauth]');
      if (!mount) return;
      const button = node('button', state.authReady ? 'Sign in again' : 'Sign in');
      button.type = 'button'; button.className = 'button';
      button.addEventListener('click', connect); mount.append(button);
    },
  };
}
