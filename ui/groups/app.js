import { subscribeLiveState } from '../shared/live-state.js';
import { openFavillaConnectModal } from '../shared/favilla-connect.js';
import {
  deleteAlias,
  deleteDeployment,
  deleteGroup,
  groupDependencies,
  removeFallback,
  updateDeployment,
  updateGroup,
} from '../routing/mutations.js';
import { openAliasForm, openConfirmDialog, openGroupForm } from '../shared/route-forms.js';
import {
  esc,
  groupAliases,
  groupDeployments,
  populateModelSuggestions,
  renderDrawer,
  renderSetupStrip,
  wireDrawerEvents,
} from './drawer.js';

const byId = id => document.getElementById(id);
const api = (...args) => window.manticeApi(...args);
const toast = message => window.manticeToast?.(message);

let routing = null;
let discovery = {};
let activeFilter = 'all';
let searchTerm = '';
let selectedGroup = null;
let saving = false;
let unsub = null;

function clone(data) {
  return JSON.parse(JSON.stringify(data));
}



function renderStats() {
  const el = byId('groupStats');
  if (!el || !routing) return;
  const groups = routing.model_groups || [];
  const active = groups.filter(g => g.enabled).length;
  const aliases = Object.keys(routing.aliases || {}).length;
  const dests = (routing.deployments || []).length;
  el.innerHTML = `
    <span><strong>${active}</strong>/${groups.length} active</span>
    <span><strong>${dests}</strong> destinations</span>
    <span><strong>${aliases}</strong> aliases</span>`;
}

function filteredGroups() {
  const groups = (routing?.model_groups || []).slice().sort((a, b) => a.name.localeCompare(b.name));
  const q = searchTerm.trim().toLowerCase();
  return groups.filter(group => {
    if (activeFilter === 'enabled' && !group.enabled) return false;
    if (activeFilter === 'disabled' && group.enabled) return false;
    if (activeFilter === 'auto' && !group.auto_optimize) return false;
    if (!q) return true;
    if (group.name.toLowerCase().includes(q)) return true;
    if (groupAliases(routing, group.name).some(a => a.toLowerCase().includes(q))) return true;
    return groupDeployments(routing, group.name).some(d =>
      d.upstream_model.toLowerCase().includes(q) || d.provider_id.toLowerCase().includes(q)
    );
  });
}

function renderTable() {
  const tbody = byId('groupsBody');
  if (!tbody || !routing) return;
  const list = filteredGroups();
  if (!list.length) {
    const msg = (routing.model_groups || []).length === 0
      ? 'No routes yet. Click "+ Route" above to create one.'
      : 'No routes match your filter.';
    tbody.innerHTML = `<tr><td colspan="6" class="empty">${esc(msg)}</td></tr>`;
    return;
  }

  tbody.innerHTML = list.map(group => {
    const dests = groupDeployments(routing, group.name);
    const aliases = groupAliases(routing, group.name);
    const activeDests = dests.filter(d => d.enabled);
    const primary = activeDests[0] || dests[0];
    const destHtml = primary
      ? `<span class="dest-pill"><span class="prov">${esc(primary.provider_id)}</span>/${esc(primary.upstream_model)}</span>`
        + (dests.length > 1 ? `<span class="more-pill">+${dests.length - 1}</span>` : '')
      : `<span class="dest-pill empty">Add destination</span>`;
    const aliasHtml = aliases.length
      ? aliases.slice(0, 3).map(a => `<span class="alias-tag">${esc(a)}</span>`).join('')
        + (aliases.length > 3 ? `<span class="more-pill">+${aliases.length - 3}</span>` : '')
      : '<span class="empty-inline">None</span>';
    const flags = [
      group.public ? '<span class="flag-dot">public</span>' : '',
      group.auto_optimize ? '<span class="flag-dot auto">auto</span>' : '',
    ].join('');
    const isSel = selectedGroup === group.name;

    return `
      <tr data-group="${esc(group.name)}" class="${isSel ? 'selected ' : ''}${group.enabled ? '' : 'is-disabled'}">
        <td><div class="route-name-cell"><span class="route-name">${esc(group.name)}</span>${flags}</div></td>
        <td><div class="dest-summary">${destHtml}</div></td>
        <td><div class="alias-inline">${aliasHtml}</div></td>
        <td><span class="badge">${esc(group.mode || 'chat')}</span></td>
        <td data-stop-row>
          <label class="switch" title="${group.enabled ? 'Disable route' : 'Enable route'}">
            <input type="checkbox" data-toggle-group="${esc(group.name)}" ${group.enabled ? 'checked' : ''}>
            <span class="switch-track"></span>
          </label>
        </td>
        <td class="col-actions" data-stop-row>
          <div class="row-actions">
            <button type="button" class="btn ghost sm" data-manage-group="${esc(group.name)}">Manage</button>
            <button type="button" class="btn ghost sm" data-edit-group="${esc(group.name)}">Edit</button>
            <button type="button" class="btn danger sm" data-delete-group="${esc(group.name)}">Delete</button>
          </div>
        </td>
      </tr>`;
  }).join('');
}

function renderAliasesPanel() {
  const panel = byId('aliasesPanel');
  const chips = byId('aliasChips');
  const count = byId('aliasCount');
  if (!panel || !chips || !routing) return;
  const entries = Object.entries(routing.aliases || {}).sort((a, b) => a[0].localeCompare(b[0]));
  if (!entries.length) {
    panel.hidden = true;
    return;
  }
  panel.hidden = false;
  count.textContent = String(entries.length);
  chips.innerHTML = entries.map(([name, target]) => `
    <span class="alias-chip">
      <span class="mono">${esc(name)}</span>
      <span class="arrow">→</span>
      <button type="button" data-manage-group="${esc(target)}" title="Open route">${esc(target)}</button>
      <button type="button" data-edit-alias="${esc(name)}" title="Retarget alias">✎</button>
      <button type="button" data-del-alias="${esc(name)}" title="Delete alias">&times;</button>
    </span>`).join('');
}

function renderAll() {
  renderSetupStrip(routing);
  renderStats();
  renderTable();
  renderAliasesPanel();
  renderDrawer({
    routing,
    discovery,
    selectedGroup,
    clearSelection: () => { selectedGroup = null; },
  });
}

async function commitDraft(draft, successMessage) {
  if (saving || !routing) throw new Error('Save already in progress');
  saving = true;
  try {
    const payload = { ...draft, if_revision: routing.revision };
    await api('/admin/routing/reset', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(payload),
    });
    routing = await api('/admin/routing');
    renderAll();
    if (successMessage) toast(successMessage);
  } finally {
    saving = false;
  }
}

async function saveMutation(mutate, successMessage) {
  if (saving || !routing) return false;
  try {
    const next = clone(routing);
    mutate(next);
    await commitDraft(next, successMessage);
    return true;
  } catch (error) {
    toast(error.message || 'Save failed');
    renderAll();
    return false;
  }
}

async function openCreateRoute() {
  if (!routing) return;
  let draft = clone(routing);
  await openGroupForm({
    getDraft: () => { draft = clone(routing); return draft; },
    group: null,
    save: async message => {
      const added = draft.model_groups.find(g => !routing.model_groups.some(o => o.name === g.name));
      if (added) selectedGroup = added.name;
      await commitDraft(draft, message);
    },
  });
}

async function openEditRoute(name) {
  const existing = (routing?.model_groups || []).find(g => g.name === name);
  if (!existing) return;
  let draft = clone(routing);
  await openGroupForm({
    getDraft: () => { draft = clone(routing); return draft; },
    group: existing,
    save: async message => {
      const renamed = draft.model_groups.find(g => !routing.model_groups.some(o => o.name === g.name));
      if (selectedGroup === name && renamed) selectedGroup = renamed.name;
      await commitDraft(draft, message);
    },
  });
}

function openDeleteRoute(name) {
  if (!routing) return;
  const deps = groupDependencies(routing, name);
  const summary = [
    deps.deployments.length ? `${deps.deployments.length} destination(s)` : '',
    deps.aliases.length ? `${deps.aliases.length} alias(es)` : '',
    deps.fallbackParents.length ? `${deps.fallbackParents.length} fallback reference(s)` : '',
  ].filter(Boolean).join(', ');
  openConfirmDialog({
    title: `Delete route ${name}?`,
    message: summary ? `This also removes ${summary}.` : 'This route will be removed.',
    confirmLabel: 'Delete route',
    onConfirm: async () => {
      const next = clone(routing);
      deleteGroup(next, name, true);
      if (selectedGroup === name) selectedGroup = null;
      await commitDraft(next, `Deleted route ${name}`);
    },
  });
}

function openAliasEditor(aliasName = '') {
  if (!routing) return;
  const enabledGroups = (routing.model_groups || []).filter(g => g.enabled);
  if (!enabledGroups.length) {
    toast('Create and enable a route before adding an alias.');
    return;
  }
  let draft = clone(routing);
  openAliasForm({
    getDraft: () => { draft = clone(routing); return draft; },
    alias: aliasName || null,
    save: message => commitDraft(draft, message),
  });
}

async function loadDiscovery() {
  try {
    const data = await api('/admin/discovery');
    const map = {};
    const providers = data?.providers || data || [];
    if (Array.isArray(providers)) {
      for (const item of providers) {
        if (item?.provider_id && Array.isArray(item.models)) {
          map[item.provider_id] = item.models.map(m => typeof m === 'string' ? m : m.id).filter(Boolean);
        }
      }
    }
    discovery = map;
    if (selectedGroup && byId('destProvider')?.value) {
      populateModelSuggestions(discovery, byId('destProvider').value);
    }
  } catch (_) { /* discovery suggestions are optional */ }
}

async function loadAll() {
  try {
    routing = await api('/admin/routing');
    renderAll();
    loadDiscovery();
  } catch (error) {
    const tbody = byId('groupsBody');
    if (tbody) tbody.innerHTML = `<tr><td colspan="6" class="empty">${esc(error.message)}</td></tr>`;
  }
}

function wireEvents(root) {
  byId('addGroup')?.addEventListener('click', openCreateRoute);
  byId('addAlias')?.addEventListener('click', () => openAliasEditor());
  byId('groupSearch')?.addEventListener('input', event => {
    searchTerm = event.target.value;
    renderTable();
  });
  byId('filterPills')?.addEventListener('click', event => {
    const btn = event.target.closest('[data-filter]');
    if (!btn) return;
    activeFilter = btn.dataset.filter;
    byId('filterPills').querySelectorAll('.pill-btn').forEach(node => {
      node.classList.toggle('active', node === btn);
    });
    renderTable();
  });
  byId('setupSteps')?.addEventListener('click', event => {
    const btn = event.target.closest('[data-setup-action]');
    if (!btn) return;
    if (btn.dataset.setupAction === 'create-route') openCreateRoute();
    if (btn.dataset.setupAction === 'connect-favilla') openFavillaConnectModal();
    if (btn.dataset.setupAction === 'open-first') {
      const first = routing?.model_groups?.[0]?.name;
      if (first) { selectedGroup = first; renderAll(); }
    }
  });

  root.addEventListener('click', event => {
    const manage = event.target.closest('[data-manage-group]');
    if (manage) { selectedGroup = manage.dataset.manageGroup; byId('drawerTestOutput').hidden = true; renderAll(); return; }
    const editBtn = event.target.closest('[data-edit-group]');
    if (editBtn) { openEditRoute(editBtn.dataset.editGroup); return; }
    const delBtn = event.target.closest('[data-delete-group]');
    if (delBtn) { openDeleteRoute(delBtn.dataset.deleteGroup); return; }
    const editAlias = event.target.closest('[data-edit-alias]');
    if (editAlias) { openAliasEditor(editAlias.dataset.editAlias); return; }
    const delAlias = event.target.closest('[data-del-alias]');
    if (delAlias) { const n = delAlias.dataset.delAlias; saveMutation(next => deleteAlias(next, n), `Removed alias ${n}`); return; }
    const delDest = event.target.closest('[data-del-dest]');
    if (delDest) { const id = delDest.dataset.delDest; saveMutation(next => deleteDeployment(next, id), 'Removed destination'); return; }
    const delFb = event.target.closest('[data-del-fallback]');
    if (delFb && selectedGroup) { const t = delFb.dataset.delFallback; saveMutation(next => removeFallback(next, selectedGroup, t), `Removed fallback ${t}`); return; }
    if (!event.target.closest('[data-stop-row]')) {
      const row = event.target.closest('tr[data-group]');
      if (row) { selectedGroup = row.dataset.group; byId('drawerTestOutput').hidden = true; renderAll(); }
    }
  });

  root.addEventListener('change', event => {
    const groupToggle = event.target.closest('[data-toggle-group]');
    if (groupToggle) {
      const name = groupToggle.dataset.toggleGroup;
      const existing = (routing?.model_groups || []).find(g => g.name === name);
      if (!existing) return;
      saveMutation(next => updateGroup(next, name, { ...existing, enabled: groupToggle.checked }),
        groupToggle.checked ? `Enabled ${name}` : `Disabled ${name}`);
      return;
    }
    const destToggle = event.target.closest('[data-toggle-dest]');
    if (destToggle) {
      const id = destToggle.dataset.toggleDest;
      const existing = (routing?.deployments || []).find(d => d.id === id);
      if (!existing) return;
      saveMutation(next => updateDeployment(next, id, { ...existing, enabled: destToggle.checked }),
        destToggle.checked ? 'Enabled destination' : 'Disabled destination');
    }
  });

  wireDrawerEvents({
    getState: () => ({ routing, discovery, selectedGroup }),
    closeDrawer: () => { selectedGroup = null; renderAll(); },
    openEditRoute,
    openDeleteRoute,
    saveMutation,
  });
}

export async function mount(root, ctx) {
  selectedGroup = ctx?.query?.get('route') || null;
  wireEvents(root);
  await loadAll();
  unsub = subscribeLiveState(event => {
    if (event.type === 'routing_changed') loadAll();
  });
}

export function unmount() {
  unsub?.();
  unsub = null;
}
