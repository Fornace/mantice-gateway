import { byId, button, renderInto, element, formatClock, formatDuration, formatLatency } from './dom.js';
import { providerToggle } from '../shared/provider-toggle.js';
import { executionDeployments } from './execution-chain.js';
import {
  state, currentConfig, selectedRoute, deploymentHealth, circuitRemaining, resetCreditsFor, providerFor,
} from './store.js';

function eventTone(event) {
  if (event.outcome === 'error' || event.outcome === 'attempt_error') return 'error';
  if (event.outcome === 'failover' || event.outcome === 'warning') return 'failover';
  return '';
}

function eventSummary(event) {
  const destination = event.deploymentId || event.providerId || event.group || 'routing gateway';
  if (event.reason) return `${destination} · ${event.reason}`;
  if (event.outcome === 'success') return `${destination} completed`;
  if (event.outcome === 'error') return `${destination} failed`;
  if (event.outcome === 'failover') return `Failing over from ${destination}`;
  return `${destination} · ${event.kind}`;
}

const VISIBLE_EVENT_LIMIT = 160;
let lastEventRender = {
  list: null, scope: null, outcome: null, route: null, count: -1, lastSeq: null, selected: null,
};

function eventListItem(event) {
  return element('li', { 'data-render-key': `event:${event.sequence}` }, eventRow(event));
}

function updateSelectedEventRow(list, previous, next) {
  if (previous !== null && previous !== undefined) {
    list.querySelector(`[data-select-event="${previous}"]`)?.classList.remove('active');
  }
  if (next !== null && next !== undefined) {
    list.querySelector(`[data-select-event="${next}"]`)?.classList.add('active');
  }
}

export function renderEvents() {
  const list = byId('eventList');
  if (!list) return;
  const scope = byId('eventScopeFilter')?.value || 'all';
  const outcome = byId('eventOutcomeFilter')?.value || 'all';
  const currentRoute = state.selected;

  let filtered = state.events;
  if (scope === 'selected' && currentRoute) {
    const aliases = state.routing?.aliases;
    filtered = filtered.filter(event =>
      event.group === currentRoute
      || (aliases && aliases[event.group] === currentRoute)
      || (aliases && aliases[currentRoute] === event.group)
    );
  }
  if (outcome === 'errors') {
    filtered = filtered.filter(event => event.outcome === 'error' || event.outcome === 'attempt_error');
  } else if (outcome === 'failovers') {
    filtered = filtered.filter(event => event.outcome === 'failover' || event.outcome === 'warning');
  } else if (outcome === 'success') {
    filtered = filtered.filter(event => event.outcome === 'success');
  }

  const badge = byId('eventCountBadge');
  if (badge) badge.textContent = `${filtered.length}`;

  const lastSeq = filtered.length ? filtered[filtered.length - 1].sequence : null;
  const sameView = lastEventRender.list === list
    && lastEventRender.scope === scope
    && lastEventRender.outcome === outcome
    && lastEventRender.route === currentRoute;

  if (sameView && lastEventRender.count === filtered.length && lastEventRender.lastSeq === lastSeq) {
    if (lastEventRender.selected !== state.selectedEvent) {
      updateSelectedEventRow(list, lastEventRender.selected, state.selectedEvent);
      lastEventRender.selected = state.selectedEvent;
    }
    return;
  }

  const canPrepend = sameView
    && lastEventRender.lastSeq !== null
    && lastSeq !== null
    && lastSeq > lastEventRender.lastSeq
    && list.firstElementChild?.getAttribute('data-render-key') === `event:${lastEventRender.lastSeq}`;

  if (canPrepend) {
    const additions = [];
    for (let i = filtered.length - 1; i >= 0; i--) {
      if (filtered[i].sequence <= lastEventRender.lastSeq) break;
      additions.push(filtered[i]);
      if (additions.length >= VISIBLE_EVENT_LIMIT) break;
    }
    if (additions.length && additions.length < VISIBLE_EVENT_LIMIT) {
      const frag = document.createDocumentFragment();
      for (const event of additions) frag.append(eventListItem(event));
      list.prepend(frag);
      while (list.children.length > VISIBLE_EVENT_LIMIT) list.lastElementChild?.remove();
      if (lastEventRender.selected !== state.selectedEvent) {
        updateSelectedEventRow(list, lastEventRender.selected, state.selectedEvent);
      }
      lastEventRender = {
        list, scope, outcome, route: currentRoute,
        count: filtered.length, lastSeq, selected: state.selectedEvent,
      };
      if (byId('followEvents')?.checked) list.scrollTop = 0;
      return;
    }
  }

  const visible = filtered.slice(-VISIBLE_EVENT_LIMIT).reverse();
  const frag = document.createDocumentFragment();
  if (!visible.length) {
    frag.append(element('li', { className: 'empty-copy', text: 'No matching events.' }));
  } else {
    for (const event of visible) frag.append(eventListItem(event));
  }
  list.replaceChildren(frag);
  lastEventRender = {
    list, scope, outcome, route: currentRoute,
    count: filtered.length, lastSeq, selected: state.selectedEvent,
  };
  if (byId('followEvents')?.checked) list.scrollTop = 0;
}

function eventRow(event) {
  const row = button('', {
    className: `event-row${state.selectedEvent === event.sequence ? ' active' : ''}`,
    'data-select-event': event.sequence,
    'aria-label': `${event.kind}: ${eventSummary(event)}`,
  });
  row.append(
    element('span', { className: 'event-time', text: formatClock(event.at) }),
    element('span', { className: `event-kind ${eventTone(event)}`, text: event.kind }),
    element('span', { className: 'event-summary', text: eventSummary(event), title: eventSummary(event) }),
    element('span', { className: 'event-latency', text: formatLatency(event.latencyMs) }),
  );
  return row;
}

function definitionList(entries) {
  const list = element('dl', { className: 'intel-grid' });
  for (const [label, value] of entries) {
    if (value === undefined || value === null || value === '') continue;
    list.append(element('dt', { text: label }), element('dd', { text: value }));
  }
  return list;
}

function eventCard(event) {
  return element('article', { className: 'intel-card', 'data-render-key': `event:${event.sequence}` }, [
    element('h3', { text: `Request ${event.requestId || 'event'}` }),
    definitionList([
      ['Sequence', event.sequence],
      ['Time', new Date(event.at).toLocaleString()],
      ['Stage', event.kind],
      ['Outcome', event.outcome],
      ['Route', event.group],
      ['Provider', event.providerId],
      ['Deployment', event.deploymentId],
      ['Latency', formatLatency(event.latencyMs)],
      ['Status', event.status],
      ['HTTP status', event.httpStatus],
      ['Attempt', event.attempt],
      ['Failover depth', event.failoverDepth],
      ['Candidates', event.candidateCount],
      ['Endpoint', event.endpoint],
    ]),
    event.reason ? element('p', { className: 'reason', text: event.reason }) : null,
  ]);
}

function deploymentCard(deployment) {
  const health = deploymentHealth(deployment);
  const circuit = health.circuit;
  const rows = [
    ['Provider', deployment.provider_id],
    ['Model', deployment.upstream_model],
    ['Priority / weight', `P${deployment.priority} / W${deployment.weight}`],
    ['Status', health.label],
  ];
  if (circuit) rows.push(
    ['Quarantine remaining', formatDuration(circuitRemaining(circuit))],
    ['Failure kind', circuit.failure_kind],
    ['HTTP status', circuit.http_status],
    ['Recorded failures', circuit.failure_count],
    ['Last failure', new Date(circuit.updated_at * 1000).toLocaleString()],
    ['Expires', new Date(circuit.expires_at * 1000).toLocaleString()],
  );
  const resetInfo = resetCreditsFor(deployment.provider_id);
  if (resetInfo && resetInfo.available_count > 0) {
    const exp = resetInfo.expires_at ? new Date(resetInfo.expires_at).toLocaleString() : 'none';
    rows.push(['Reset credits', `${resetInfo.available_count} available (expires ${exp})`]);
  }
  return element('article', { className: 'intel-card', 'data-render-key': `deployment:${deployment.id}` }, [
    element('div', { className: 'intel-card-head' }, [
      element('h3', { text: deployment.id }),
      button('Reset quota', {
        className: 'reset-btn',
        'data-reset-quota': deployment.id,
        title: `Reset quota / clear circuit for ${deployment.upstream_model}`,
      }),
    ]),
    providerFor(deployment) ? providerToggle(providerFor(deployment), state.recovering) : null,
    definitionList(rows),
    circuit?.reason ? element('p', { className: 'reason', text: circuit.reason }) : null,
  ]);
}

export function renderInspector() {
  renderInto(byId('inspectorBody'), buildInspector);
}

function buildInspector(body) {
  const selectedEvent = state.events.find(event => event.sequence === state.selectedEvent);
  if (selectedEvent) body.append(eventCard(selectedEvent));
  const route = selectedRoute();
  const deployments = route ? executionDeployments(route.target, currentConfig()) : [];
  const selectedDeployment = deployments.find(item => item.id === state.selectedDeployment);
  if (selectedDeployment) body.append(deploymentCard(selectedDeployment));
  const quarantined = deployments.filter(item => !deploymentHealth(item).eligible);
  if (!selectedEvent && !selectedDeployment && quarantined.length) {
    body.append(element('p', { className: 'empty-copy', text: `${quarantined.length} destination${quarantined.length === 1 ? '' : 's'} currently quarantined.` }));
    for (const deployment of quarantined) body.append(deploymentCard(deployment));
  }
  if (!body.childNodes.length) body.append(element('p', {
    className: 'empty-copy',
    text: 'Select an event or destination.',
  }));
}
