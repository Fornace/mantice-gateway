import { iconSvg } from '../shared/icons.js';
import { confirmAction } from '../shared/confirm.js';
import { createExternalAuth } from './plugin-auth.js';

let providerTypes = [];
const post = value => ({ method: 'POST', headers: { 'content-type': 'application/json' }, body: JSON.stringify(value) });
const pluginPath = id => `/admin/plugins/${encodeURIComponent(id)}`;
const iconButton = (icon, label, attrs = '') => `<button type="button" class="icon-button" title="${label}" aria-label="${label}" ${attrs}>${iconSvg(icon)}</button>`;

export const externalPlugin = {
  get providerPresets() {
    return providerTypes.map(type => ({
      slug: `ext-${type.id}`, name: type.name || type.id, kind: type.id,
      base_url: type.baseUrl || `plugin://${type.id}`, protocol: 'plugin',
      auth_kind: type.authMode === 'credential' ? 'bearer' : 'none',
      blurb: type.authMode === 'interactive' ? 'Sign in' : '',
    }));
  },
  providerAccount(provider) {
    const kind = providerTypes.find(type => type.id === provider.kind && type.authMode === 'interactive');
    if (kind) return { preset: `ext-${kind.id}`, label: 'Sign in' };
  },
  createProviderAuth(deps) {
    return createExternalAuth(deps, provider => providerTypes.find(type => type.id === provider.kind && type.authMode === 'interactive'));
  },
};

export function mountPlugins({ api, escapeHtml: esc, toast, refresh }) {
  const panel = document.getElementById('pluginsPanel');
  const list = panel.querySelector('[data-plugin-list]');
  const dialog = document.getElementById('pluginManager');
  const heading = dialog.querySelector('h2');
  const content = dialog.querySelector('[data-plugin-content]');
  const info = dialog.querySelector('[data-plugin-message]');
  const pending = new Set();
  let data = { plugins: [], repositories: [], platform: '' };
  let lastRender = '';
  let loadId = 0;
  let connectSpec = null;
  let view = '';
  let loading = false;

  function render() {
    const html = data.plugins.map(row => {
      const status = row.enabled ? row.status : 'disabled';
      const name = esc(row.name || row.id);
      const disabled = pending.has(row.id);
      return `<li class="plugin-row" data-installed="${esc(row.id)}">
        <span class="dot ${status === 'healthy' ? 'live' : status === 'error' ? 'bad' : ''}" title="${esc(row.lastError || status)}" role="img" aria-label="${esc(status)}"></span>
        <span class="plugin-label"><strong>${name}</strong><small>${esc(row.version)}</small></span>
        <span class="chip">${esc(row.mode)}</span><div class="plugin-actions">
        ${iconButton('rotate', `Restart ${name}`, `data-plugin-op="restart" ${!row.enabled || disabled ? 'disabled' : ''}`)}
        ${iconButton('power', `${row.enabled ? 'Disable' : 'Enable'} ${name}`, `data-plugin-op="toggle" ${disabled ? 'disabled' : ''}`)}
        ${iconButton('trash', `Remove ${name}`, `data-plugin-op="remove" ${disabled ? 'disabled' : ''}`)}</div></li>`;
    }).join('') || '<li class="empty">No plugins installed</li>';
    if (lastRender !== html) { lastRender = html; list.innerHTML = html; }
  }

  async function load(showError = true) {
    const ticket = ++loadId;
    try {
      const snapshot = await api('/admin/plugins');
      if (ticket !== loadId) return;
      data = snapshot;
      providerTypes = snapshot.providerTypes;
      render();
    } catch (error) {
      if (ticket !== loadId) return;
      if (showError) toast(error.message);
      if (!lastRender) list.textContent = 'Could not load plugins.';
    }
  }

  function report(message = '') { info.textContent = message; info.hidden = !message; }
  function dialogView(type, spec = null) {
    view = type;
    connectSpec = spec;
    report();
    heading.textContent = type === 'repo' ? 'Add Repo' : 'Connect Server';
    content.innerHTML = `<form data-plugin-form>
      <label class="composer-field">${type === 'repo' ? 'Repository URL' : 'Server URL'}<input name="url" type="url" required placeholder="https://" value="${esc(spec?.url || '')}"></label>
      ${type === 'repo' ? '' : '<label class="composer-field">Token <small>Optional</small><input name="token" type="password" autocomplete="off"></label>'}
      <button class="primary" type="submit">${type === 'repo' ? 'Subscribe' : 'Connect'}</button>
    </form>${type === 'repo' ? '<div data-plugin-catalog></div>' : ''}`;
    if (type === 'repo') catalog();
    if (!dialog.open) dialog.showModal();
    content.querySelector('[name=url]').focus();
  }

  function catalog() {
    const node = content.querySelector('[data-plugin-catalog]');
    if (!node) return;
    node.innerHTML = data.repositories.map(repo => `<section class="plugin-repo" data-repo="${esc(repo.id)}">
      <div class="plugin-repo-head"><strong>${esc(repo.name)}</strong><div class="plugin-actions">
      ${iconButton('rotate', `Refresh ${esc(repo.name)}`, 'data-repo-op="refresh"')}
      ${iconButton('trash', `Remove ${esc(repo.name)}`, 'data-repo-op="delete"')}</div></div>
      <ul class="plugin-list">${repo.plugins.map(plugin => {
        const { runtime = {} } = plugin;
        const installed = data.plugins.some(item => item.id === plugin.id);
        const available = !!(runtime.binaries?.[data.platform] || runtime.remoteUrl);
        return `<li class="plugin-row" data-candidate="${esc(plugin.id)}">
          <span class="plugin-label"><strong>${esc(plugin.name)}</strong><small>${esc(plugin.version)}</small></span>
          ${installed ? '<span class="chip">Installed</span>' : `<div class="plugin-actions">
          ${available ? '<button type="button" class="button" data-repo-op="install">Install</button>' : ''}
          ${runtime.oci?.image ? '<button type="button" class="button" data-repo-op="copy">Copy Docker command</button><button type="button" class="button" data-repo-op="oci">Connect OCI</button>' : ''}
          ${!available && !runtime.oci?.image ? '<small>No compatible release</small>' : ''}</div>`}</li>`;
      }).join('')}</ul></section>`).join('');
  }

  async function subscribe(url) {
    await api('/admin/plugins/repos', post({ url }));
    await load();
    catalog();
  }

  async function busy(action) {
    if (loading) return;
    loading = true;
    [...content.querySelectorAll('button')].forEach(button => button.disabled = true);
    report();
    try { await action(); } catch (error) { report(error.message); }
    finally {
      loading = false;
      content.querySelectorAll('button').forEach(button => button.disabled = false);
    }
  }

  dialog.addEventListener('close', () => { content.replaceChildren(); connectSpec = null; report(); });
  dialog.querySelector('[data-plugin-close]').addEventListener('click', () => dialog.close());
  panel.querySelector('[data-add-repo]').addEventListener('click', () => dialogView('repo'));
  panel.querySelector('[data-connect-server]').addEventListener('click', () => dialogView('connect'));
  content.addEventListener('submit', event => {
    event.preventDefault();
    const form = Object.fromEntries(new FormData(event.target));
    busy(async () => {
      if (view === 'repo') return subscribe(form.url);
      await api('/admin/plugins/install', post({ ...connectSpec?.request, endpointUrl: form.url, authToken: form.token }));
      dialog.close(); await load(); await refresh(false);
    });
  });
  content.addEventListener('click', event => {
    const op = event.target.closest('[data-repo-op]')?.dataset.repoOp;
    if (!op) return;
    const id = event.target.closest('[data-repo]').dataset.repo;
    const target = `/admin/plugins/repos/${encodeURIComponent(id)}`;
    const pluginId = event.target.closest('[data-candidate]')?.dataset.candidate;
    const plugin = data.repositories.find(row => row.id === id)?.plugins.find(row => row.id === pluginId);
    if (op === 'oci') return dialogView('connect', { request: { repoId: id, pluginId, mode: 'oci' } });
    busy(async () => {
      if (op === 'copy') {
        const image = plugin.runtime.oci.image;
        if (!/^[a-zA-Z0-9][a-zA-Z0-9._/:@-]*$/.test(image)) throw new Error('Invalid container image.');
        const command = `docker run --rm --network mantice-net --name ${pluginId} -e HOST=0.0.0.0 -e PORT=8787 -e MANTICE_PLUGIN_SECRET ${image}`;
        if (navigator.clipboard) await navigator.clipboard.writeText(command);
        else throw new Error(command);
        report(`Copied. Server URL: http://${pluginId}:8787`);
        return;
      }
      if (op === 'delete') await api(target, { method: 'DELETE' });
      if (op === 'refresh') await api(`${target}/refresh`, post({}));
      if (op === 'install') await api('/admin/plugins/install', post({ repoId: id, pluginId }));
      await load(); catalog();
      if (op === 'install') await refresh(false);
    });
  });
  list.addEventListener('click', async event => {
    const op = event.target.closest('[data-plugin-op]')?.dataset.pluginOp;
    const id = event.target.closest('[data-installed]')?.dataset.installed;
    const row = data.plugins.find(item => item.id === id);
    if (!op || !row || pending.has(id)) return;
    if (op === 'remove' && !await confirmAction(`Remove ${row.name}?`, { title: 'Remove plugin' })) return;
    pending.add(id); render();
    try {
      const reply = await api(op === 'remove' ? pluginPath(id) : `${pluginPath(id)}/${op}`,
        op === 'remove' ? { method: 'DELETE' } : post(op === 'toggle' ? { enabled: !row.enabled } : {}));
      if (reply.lastError) toast(reply.lastError);
      await load(); await refresh(false);
    } catch (error) { toast(error.message); }
    finally { pending.delete(id); render(); }
  });

  let openedLink = null;
  async function enter() {
    const url = new URLSearchParams(location.search).get('addRepo');
    if (url && url !== openedLink) {
      openedLink = url;
      dialogView('repo', { url });
      await busy(async () => {
        const previewNode = document.createElement('p');
        const preview = await api('/admin/plugins/repos/preview', post({ url }));
        if (!dialog.open || view !== 'repo' || content.querySelector('[name=url]')?.value !== url) return;
        previewNode.textContent = `${preview.name}: ${preview.plugins.map(plugin => plugin.name).join(', ') || 'No plugins'}`;
        content.querySelector('[data-plugin-form]').after(previewNode);
        await load(); catalog();
      });
    } else await load();
  }
  const onView = event => {
    if (event.detail.view === 'providers') enter();
    else if (dialog.open) dialog.close();
  };
  document.addEventListener('mantice:view-changed', onView);
  const timer = setInterval(() => {
    if (!document.hidden && !dialog.open && panel.closest('[data-page]').classList.contains('active')) load(false);
  }, 8000);
  return () => {
    loadId++;
    document.removeEventListener('mantice:view-changed', onView);
    clearInterval(timer);
    if (dialog.open) dialog.close();
  };
}
