import { api, byId, button, clear, element, toast } from './dom.js';
import { state, providerFor, deploymentHealth, emit } from './store.js';
import { providerToggle } from '../shared/provider-toggle.js';

export async function handleCheckRoute(deploymentId) {
  try {
    const result = await api('/admin/provider-probes/run', {
      method: 'POST', body: JSON.stringify({ deployment_id: deploymentId }),
    });
    toast(result.ok ? 'Verified' : result.error || result.detail?.raw_provider_response || 'Check failed');
    emit('refresh-requested');
  } catch (error) {
    toast(`Check failed: ${error.message}`);
  }
}

export async function handleResetQuota(deploymentId) {
  try {
    const res = await api(`/admin/deployments/${encodeURIComponent(deploymentId)}/reset-quota`, {
      method: 'POST',
    });
    toast(res.message || 'Quota reset.');
    emit('render');
  } catch (err) {
    toast(`Reset failed: ${err.message}`);
  }
}

export async function handleFixCredential(providerId) {
  const provider = state.providers?.get(providerId)
    || state.routing?.providers?.find(p => p.id === providerId);
  if (!provider) {
    window.manticeToast?.(`Provider ${providerId} not found.`);
    return;
  }
  for (const plugin of globalThis.MANTICE_PLUGINS || []) {
    if (await plugin.fixRoutingCredential?.(provider)) return;
  }
  await window.manticeNavigate(`/providers?provider=${encodeURIComponent(providerId)}`);
}

export function showCircuitDetails(deploymentId) {
  const deployment = state.draft?.deployments?.find(d => d.id === deploymentId)
    || state.routing?.deployments?.find(d => d.id === deploymentId);
  if (!deployment) return;
  const health = deploymentHealth(deployment);
  const circuit = health.circuit;
  const provider = providerFor(deployment);
  const providerName = provider?.name || deployment.provider_id;
  const isBadCred = circuit?.diagnosis?.kind === 'authentication' || circuit?.http_status === 401;

  const titleNode = byId('errorDetailsTitle');
  const subNode = byId('errorDetailsSubtitle');
  if (titleNode) titleNode.textContent = `${deployment.upstream_model} · ${isBadCred ? 'Bad Credential' : (health.label || 'Circuit Error')}`;
  if (subNode) subNode.textContent = `Provider: ${providerName} (${deployment.provider_id})`;

  const body = clear(byId('errorDetailsBody'));
  if (provider) body.append(providerToggle(provider, state.recovering));
  const rows = [
    ['Deployment', deployment.id],
    ['Status', health.label],
    ['HTTP status', circuit ? String(circuit.http_status || '—') : '—'],
    ['Failure kind', circuit?.failure_kind || '—'],
    ['Recorded failures', circuit ? String(circuit.failure_count || 0) : '0'],
  ];
  if (circuit?.updated_at) {
    rows.push(['Last failure', new Date(circuit.updated_at * 1000).toLocaleString()]);
  }
  if (circuit?.expires_at) {
    rows.push(['Quarantine expires', new Date(circuit.expires_at * 1000).toLocaleString()]);
  }

  body.append(element('div', { className: 'error-summary-box' }, [
    element('strong', { className: isBadCred ? 'danger-text' : 'warn-text', text: circuit?.diagnosis?.summary || 'No summary recorded' }),
  ]));

  const dl = element('dl', { className: 'intel-dl' });
  for (const [k, v] of rows) {
    dl.append(element('dt', { text: k }), element('dd', { text: v }));
  }
  body.append(dl);

  if (circuit?.reason) {
    body.append(element('h3', { text: 'Raw upstream response' }));
    body.append(element('pre', { className: 'raw-error-pre' }, [
      element('code', { text: circuit.reason }),
    ]));
  }

  const actions = clear(byId('errorDetailsActions'));
  actions.append(button('Check', { 'data-check-route': deployment.id }));
  if (isBadCred) {
    actions.append(button('Fix credential', {
      className: 'primary fix-btn',
      'data-fix-credential': deployment.provider_id,
    }));
  } else {
    actions.append(button('Reset quota', {
      className: 'primary reset-btn',
      'data-reset-quota': deployment.id,
    }));
  }

  byId('errorDetailsDialog')?.showModal();
}

export function bindErrorDialog(signal) {
  const close = () => byId('errorDetailsDialog')?.close();
  byId('closeErrorDetailsDialog')?.addEventListener('click', close, { signal });
  byId('dismissErrorDetailsDialog')?.addEventListener('click', close, { signal });
}
