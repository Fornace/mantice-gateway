import { changeSort, filterRows, pageRows, pagerHtml, sortRows } from '../shared/data-table.js';

export function quarantineReason(reason) {
  try {
    const body = JSON.parse(reason);
    return body?.error?.message || body?.message || reason;
  } catch (_) { return reason || '—'; }
}

export function mountStatsActivity(deps) {
  const state = { key: 'requests', direction: 'desc', page: 1, query: '', kind: 'all' };
  let latest = [];
  let latestQuarantines = [];
  let quarantinePage = 1;
  const byId = deps.byId;

  const routeUrl = values => {
    const query = new URLSearchParams({ ...values, range: deps.getRange() });
    return `/routing?${query.toString()}`;
  };

  function rows(data) {
    const total = Number(data.recorded_requests || 0);
    const providers = Object.entries(data.provider_requests || {}).map(([name, requests]) => {
      const configured = (deps.app().providers || []).find(item => item.id === name);
      const detail = configured ? deps.providerState(configured)[1] : 'Historical';
      return { kind: 'Provider', name, detail, requests: Number(requests), share: total ? Number(requests) / total : 0, href: routeUrl({ provider: name, view: 'balancing' }) };
    });
    const routes = Object.entries(data.model_requests || {}).map(([name, requests]) => ({
      kind: 'Route', name, detail: 'Public model', requests: Number(requests),
      share: total ? Number(requests) / total : 0, href: routeUrl({ route: name, view: 'balancing' }),
    }));
    const deployments = Object.entries(data.deployment_requests || {}).map(([id, requests]) => {
      const deployment = (deps.app().routing?.deployments || []).find(item => item.id === id);
      return {
        kind: 'Deployment', name: deployment?.model_group || id,
        detail: deployment ? `${deployment.provider_id} · ${deployment.upstream_model}` : id,
        requests: Number(requests), share: total ? Number(requests) / total : 0,
        href: deployment ? routeUrl({ route: deployment.model_group, deployment: id, view: 'balancing' }) : '',
      };
    });
    return [...providers, ...routes, ...deployments];
  }

  function render() {
    const scoped = state.kind === 'all' ? latest : latest.filter(row => row.kind === state.kind);
    const filtered = filterRows(scoped, state.query, ['kind', 'name', 'detail']);
    const result = pageRows(sortRows(filtered, state.key, state.direction), state.page);
    state.page = result.page;
    byId('statsActivityBody').innerHTML = result.rows.map(row => `<tr>
      <td>${deps.escapeHtml(row.kind)}</td>
      <td class="primary-cell">${row.href ? `<a href="${deps.escapeHtml(row.href)}">${deps.escapeHtml(row.name)}</a>` : deps.escapeHtml(row.name)}<small>${deps.escapeHtml(row.detail)}</small></td>
      <td class="num"><strong>${deps.number(row.requests)}</strong></td>
      <td class="num">${(row.share * 100).toFixed(1)}%</td>
    </tr>`).join('') || '<tr><td class="empty" colspan="4">No matching activity.</td></tr>';
    byId('statsActivityPager').innerHTML = pagerHtml('stats-activity', result);
    document.querySelectorAll('[data-stats-activity-sort]').forEach(button => {
      const selected = button.dataset.statsActivitySort === state.key;
      button.parentElement.setAttribute('aria-sort', selected ? `${state.direction}ending` : 'none');
      button.querySelector('span').textContent = selected ? (state.direction === 'asc' ? '↑' : '↓') : '';
    });
  }

  function renderData(data) { latest = rows(data); render(); }

  function renderQuarantineRows() {
    const result = pageRows(latestQuarantines, quarantinePage);
    quarantinePage = result.page;
    byId('currentQuarantines').innerHTML = result.rows.map(circuit => {
      const remaining = circuit.state === 'half_open' ? 'Probe' : `${Math.max(0, Math.ceil((circuit.expires_at || 0) - Date.now() / 1000))}s`;
      const status = circuit.failure_kind === 'http' ? `HTTP ${circuit.http_status}` : 'Transport';
      return `<tr><td class="primary-cell">${deps.escapeHtml(circuit.provider_id)}<small>${deps.escapeHtml(circuit.upstream_model)}</small></td><td>${deps.escapeHtml(status)}</td><td class="reason-cell">${deps.escapeHtml(quarantineReason(circuit.reason))}</td><td class="num">${deps.escapeHtml(remaining)}</td></tr>`;
    }).join('') || '<tr><td class="empty" colspan="4">No quarantines.</td></tr>';
    byId('quarantinePager').innerHTML = pagerHtml('stats-quarantines', result);
  }

  function renderQuarantines(payload) {
    latestQuarantines = (payload.data || []).filter(item => item.state === 'open' || item.state === 'half_open');
    byId('quarantinePolicy').textContent = `${Math.round((payload.configured_ttl_seconds || 1200) / 60)}m · now`;
    renderQuarantineRows();
  }

  const onInput = event => {
    if (event.target.id === 'statsActivitySearch') state.query = event.target.value;
    else if (event.target.id === 'statsActivityKind') state.kind = event.target.value;
    else return;
    state.page = 1;
    render();
  };
  const onClick = event => {
    const sort = event.target.closest('[data-stats-activity-sort]');
    const page = event.target.closest('[data-table="stats-activity"]');
    const quarantine = event.target.closest('[data-table="stats-quarantines"]');
    if (sort) changeSort(state, sort.dataset.statsActivitySort, ['kind', 'name']);
    else if (page) state.page = Number(page.dataset.page);
    else if (quarantine) { quarantinePage = Number(quarantine.dataset.page); renderQuarantineRows(); return; }
    else return;
    render();
  };
  document.addEventListener('input', onInput);
  document.addEventListener('change', onInput);
  document.addEventListener('click', onClick);
  return { render: renderData, renderQuarantines, cleanup() {
    document.removeEventListener('input', onInput);
    document.removeEventListener('change', onInput);
    document.removeEventListener('click', onClick);
  } };
}
