import {
  addFallback,
  createAlias,
  createDeployment,
  updateGroup,
} from '../routing/mutations.js';

const byId = id => document.getElementById(id);

export function esc(value) {
  return String(value ?? '').replace(/[&<>"']/g, ch => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[ch]));
}

export function groupAliases(routing, name) {
  return Object.entries(routing?.aliases || {})
    .filter(([, target]) => target === name)
    .map(([alias]) => alias)
    .sort();
}

export function groupDeployments(routing, name) {
  return (routing?.deployments || [])
    .filter(item => item.model_group === name)
    .sort((a, b) => (a.priority - b.priority) || a.id.localeCompare(b.id));
}

export function groupFallbacks(routing, name) {
  return (routing?.fallbacks?.[name] || []).slice();
}

export function renderSetupStrip(routing) {
  const strip = byId('setupStrip');
  const stepsEl = byId('setupSteps');
  if (!strip || !stepsEl || !routing) return;
  const hasProviders = (routing.providers || []).length > 0;
  const hasRoutes = (routing.model_groups || []).length > 0;
  const hasDests = (routing.deployments || []).length > 0;
  if (hasProviders && hasRoutes && hasDests) {
    strip.hidden = true;
    return;
  }
  strip.hidden = false;
  const steps = [
    { num: '1', done: hasProviders, label: hasProviders ? 'Provider connected' : 'Connect a provider', href: '/providers?add=1' },
    { num: '2', done: hasRoutes && hasDests, label: hasRoutes && hasDests ? 'Route ready' : hasRoutes ? 'Add destination to route' : 'Create first route', action: hasRoutes ? 'open-first' : 'create-route' },
    { num: '3', done: false, label: 'Connect Favilla or create API key', action: 'connect-favilla' },
  ];
  stepsEl.innerHTML = steps.map(step => {
    const inner = `<span class="setup-step-main"><span class="setup-num">${step.done ? '✓' : step.num}</span><span>${esc(step.label)}</span></span><span class="setup-arrow">→</span>`;
    return step.href
      ? `<a class="setup-step ${step.done ? 'done' : ''}" href="${step.href}">${inner}</a>`
      : `<button type="button" class="setup-step ${step.done ? 'done' : ''}" data-setup-action="${step.action}">${inner}</button>`;
  }).join('');
}

export function populateModelSuggestions(discovery, providerId) {
  const list = byId('destModelSuggestions');
  if (!list) return;
  const models = discovery?.[providerId] || [];
  list.innerHTML = models.slice(0, 120).map(m => `<option value="${esc(m)}">`).join('');
}

export function renderDrawer({ routing, discovery, selectedGroup, clearSelection }) {
  const drawer = byId('routeDrawer');
  const scrim = byId('drawerScrim');
  if (!drawer || !scrim) return;
  if (!selectedGroup || !routing) {
    drawer.hidden = true;
    scrim.hidden = true;
    return;
  }
  const group = (routing.model_groups || []).find(g => g.name === selectedGroup);
  if (!group) {
    clearSelection();
    drawer.hidden = true;
    scrim.hidden = true;
    return;
  }

  drawer.hidden = false;
  scrim.hidden = false;
  byId('drawerTitle').textContent = group.name;
  byId('drawerMode').textContent = group.mode || 'chat';
  byId('drawerEnabled').checked = Boolean(group.enabled);
  byId('drawerFlags').innerHTML = [
    group.public ? '<span class="flag-dot">public</span>' : '',
    group.auto_optimize ? '<span class="flag-dot auto">auto-opt</span>' : '',
  ].join('');

  const dests = groupDeployments(routing, group.name);
  byId('drawerDestCount').textContent = String(dests.length);
  byId('drawerDestList').innerHTML = dests.length
    ? dests.map(d => `
        <div class="dest-item ${d.enabled ? '' : 'off'}">
          <div class="dest-info">
            <div class="dest-model">${esc(d.upstream_model)}</div>
            <div class="dest-meta">${esc(d.provider_id)} · tier ${d.priority} · weight ${d.weight}</div>
          </div>
          <div class="dest-controls">
            <label class="switch" title="${d.enabled ? 'Disable destination' : 'Enable destination'}">
              <input type="checkbox" data-toggle-dest="${esc(d.id)}" ${d.enabled ? 'checked' : ''}>
              <span class="switch-track"></span>
            </label>
            <button type="button" class="btn danger sm" data-del-dest="${esc(d.id)}" title="Remove destination">&times;</button>
          </div>
        </div>`).join('')
    : '<p class="empty-inline">No destinations attached yet. Add one below.</p>';

  const providers = (routing.providers || []).slice().sort((a, b) => a.id.localeCompare(b.id));
  const provSel = byId('destProvider');
  const prevProv = provSel.value;
  if (!providers.length) {
    provSel.innerHTML = '<option value="">Add a provider first</option>';
    provSel.disabled = true;
  } else {
    provSel.disabled = false;
    provSel.innerHTML = providers.map(p =>
      `<option value="${esc(p.id)}">${esc(p.id)}${p.enabled ? '' : ' (disabled)'}</option>`
    ).join('');
    if (prevProv && providers.some(p => p.id === prevProv)) provSel.value = prevProv;
    populateModelSuggestions(discovery, provSel.value);
  }

  const aliases = groupAliases(routing, group.name);
  byId('drawerAliasCount').textContent = String(aliases.length);
  byId('drawerAliasList').innerHTML = aliases.length
    ? aliases.map(a => `
        <span class="removable-chip">
          <span>${esc(a)}</span>
          <button type="button" data-del-alias="${esc(a)}" title="Remove alias">&times;</button>
        </span>`).join('')
    : '<p class="empty-inline">No aliases point to this route.</p>';

  const fallbacks = groupFallbacks(routing, group.name);
  byId('drawerFallbackCount').textContent = String(fallbacks.length);
  byId('drawerFallbackList').innerHTML = fallbacks.length
    ? fallbacks.map(fb => `
        <span class="removable-chip">
          <span>${esc(fb)}</span>
          <button type="button" data-del-fallback="${esc(fb)}" title="Remove fallback">&times;</button>
        </span>`).join('')
    : '<p class="empty-inline">No fallback routes configured.</p>';

  const candidates = (routing.model_groups || [])
    .map(g => g.name)
    .filter(name => name !== group.name && !fallbacks.includes(name))
    .sort();
  const fbSel = byId('newFallbackTarget');
  fbSel.innerHTML = candidates.length
    ? candidates.map(name => `<option value="${esc(name)}">${esc(name)}</option>`).join('')
    : '<option value="">No other routes</option>';
  fbSel.disabled = !candidates.length;
}

export async function runQuickTest(selectedGroup) {
  if (!selectedGroup) return;
  const out = byId('drawerTestOutput');
  const btn = byId('drawerTestBtn');
  if (!out || !btn) return;
  btn.disabled = true;
  out.hidden = false;
  out.className = 'test-output';
  out.textContent = `Testing ${selectedGroup}...`;
  const started = performance.now();
  try {
    const response = await fetch('/v1/chat/completions', {
      method: 'POST',
      credentials: 'same-origin',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({
        model: selectedGroup,
        messages: [{ role: 'user', content: 'Reply with OK' }],
        max_tokens: 16,
      }),
    });
    const ms = Math.round(performance.now() - started);
    const data = await response.json().catch(() => ({}));
    if (!response.ok) {
      out.className = 'test-output err';
      out.textContent = `HTTP ${response.status} (${ms} ms)\n${data?.error?.message || JSON.stringify(data)}`;
    } else {
      const reply = data?.choices?.[0]?.message?.content || '(empty reply)';
      out.className = 'test-output ok';
      out.textContent = `200 OK · ${ms} ms\n${String(reply).trim().slice(0, 220)}`;
    }
  } catch (error) {
    out.className = 'test-output err';
    out.textContent = error.message || 'Test request failed';
  } finally {
    btn.disabled = false;
  }
}

export function wireDrawerEvents({
  getState,
  closeDrawer,
  openEditRoute,
  openDeleteRoute,
  saveMutation,
}) {
  byId('drawerClose')?.addEventListener('click', closeDrawer);
  byId('drawerScrim')?.addEventListener('click', closeDrawer);
  byId('drawerRename')?.addEventListener('click', () => {
    const { selectedGroup } = getState();
    if (selectedGroup) openEditRoute(selectedGroup);
  });
  byId('drawerDelete')?.addEventListener('click', () => {
    const { selectedGroup } = getState();
    if (selectedGroup) openDeleteRoute(selectedGroup);
  });
  byId('drawerTestBtn')?.addEventListener('click', () => runQuickTest(getState().selectedGroup));

  byId('drawerEnabled')?.addEventListener('change', event => {
    const { routing, selectedGroup } = getState();
    if (!selectedGroup) return;
    const existing = (routing?.model_groups || []).find(g => g.name === selectedGroup);
    if (!existing) return;
    saveMutation(next => {
      updateGroup(next, selectedGroup, { ...existing, enabled: event.target.checked });
    }, event.target.checked ? `Enabled ${selectedGroup}` : `Disabled ${selectedGroup}`);
  });

  byId('destProvider')?.addEventListener('change', event => {
    populateModelSuggestions(getState().discovery, event.target.value);
  });

  byId('addDestForm')?.addEventListener('submit', async event => {
    event.preventDefault();
    const { selectedGroup } = getState();
    if (!selectedGroup) return;
    const providerId = byId('destProvider').value;
    const model = byId('destModel').value.trim();
    const priority = Number(byId('destPriority').value || 0);
    const weight = Number(byId('destWeight').value || 1);
    if (!providerId || !model) return;
    const ok = await saveMutation(next => {
      createDeployment(next, {
        provider_id: providerId,
        upstream_model: model,
        model_group: selectedGroup,
        priority,
        weight,
        enabled: true,
      });
    }, `Added ${providerId}/${model}`);
    if (ok) byId('destModel').value = '';
  });

  byId('addAliasForm')?.addEventListener('submit', async event => {
    event.preventDefault();
    const { selectedGroup } = getState();
    if (!selectedGroup) return;
    const alias = byId('newAliasName').value.trim();
    if (!alias) return;
    const ok = await saveMutation(next => {
      createAlias(next, { name: alias, target: selectedGroup });
    }, `Added alias ${alias}`);
    if (ok) byId('newAliasName').value = '';
  });

  byId('addFallbackForm')?.addEventListener('submit', async event => {
    event.preventDefault();
    const { selectedGroup } = getState();
    if (!selectedGroup) return;
    const target = byId('newFallbackTarget').value;
    if (!target) return;
    await saveMutation(next => {
      addFallback(next, selectedGroup, target);
    }, `Added fallback ${target}`);
  });
}
