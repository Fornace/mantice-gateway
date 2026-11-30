import { filterUsers, money, number, sortedCounts, successRate, timestamp } from './model.js';
import { iconSvg } from '../shared/icons.js';
import { pageRows, pagerHtml, sortRows } from '../shared/data-table.js';

const byId = id => document.getElementById(id);
function element(tag, attributes = {}, children = []) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) {
    if (name === 'className') node.className = value;
    else if (name === 'text') node.textContent = value;
    else if (name === 'html') node.innerHTML = value;
    else node.setAttribute(name, value);
  }
  node.append(...children);
  return node;
}

function action(kind, id, verb, label, icon, danger = false) {
  return element('button', {
    type: 'button', className: `row-action${danger ? ' danger' : ''}`,
    [`data-${kind}-action`]: verb, [`data-${kind}`]: id,
    title: label, 'aria-label': label, html: iconSvg(icon),
  });
}

function value(label, text, tone = '') {
  return element('div', { className: `usage-value ${tone}`, 'data-label': label }, [
    element('span', { text }),
  ]);
}

function keyPolicy(token) {
  const usage = token.usage || {};
  const entries = [
    ['Models', (token.allowed_models || []).join(', ') || 'All'],
    ['Requests', token.request_limit ? `${number(token.requests_used)} / ${number(token.request_limit)}` : 'Unlimited'],
    ['Tokens', token.token_limit ? `${number(token.tokens_used)} / ${number(token.token_limit)}` : 'Unlimited'],
    ['Budget', token.max_budget_usd ? `${money(token.spend_usd)} / ${money(token.max_budget_usd)}` : 'Unlimited'],
    ['Expires', token.expires_at ? timestamp(token.expires_at) : 'Never'],
    ['Last used', timestamp(usage.last_seen_at)],
    ...[['Providers', usage.provider_requests], ['Observed models', usage.model_requests], ['Circuit reasons', usage.circuit_reasons]]
      .map(([label, counts]) => [label, sortedCounts(counts).map(([key, count]) => `${key} (${number(count)})`).join(', ')])
      .filter(([, text]) => text),
  ];
  return element('details', { className: 'key-policy' }, [
    element('summary', {}, [element('span', { text: 'Policy and activity' }), element('span', { html: iconSvg('chevron') })]),
    element('dl', {}, entries.flatMap(([label, text]) => [element('dt', { text: label }), element('dd', { text })])),
  ]);
}

function keyCard(token) {
  const usage = token.usage || {};
  const label = token.label || 'Unnamed key';
  return element('article', { className: 'key-card' }, [
    element('header', { className: 'key-head' }, [
      element('div', { className: 'key-name' }, [
        element('strong', { text: label, title: label }),
        element('span', { text: token.fingerprint, title: token.fingerprint }),
      ]),
      element('span', { className: `key-state${token.enabled ? ' enabled' : ''}`, text: token.enabled ? 'Enabled' : 'Disabled' }),
      element('div', { className: 'key-actions' }, [
        action('token', token.fingerprint, 'edit', `Edit ${label}`, 'pencil'),
        action('token', token.fingerprint, 'toggle', `${token.enabled ? 'Disable' : 'Enable'} ${label}`, token.enabled ? 'pause' : 'play'),
        action('token', token.fingerprint, 'delete', `Delete ${label}`, 'trash', true),
      ]),
    ]),
    element('div', { className: 'key-usage' }, [
      value('Requests', number(usage.recorded_requests)), value('Success', successRate(usage)),
      value('Failures', number(usage.failures), Number(usage.failures) ? 'bad' : ''),
      value('Tokens', number(Number(usage.input_tokens || 0) + Number(usage.output_tokens || 0))),
      value('Cost', money(usage.cost_usd)), value('Circuits', number(usage.circuit_open_events), Number(usage.circuit_open_events) ? 'warn' : ''),
    ]),
    keyPolicy(token),
  ]);
}

function userCard(user, groups, open) {
  const usage = user.usage || {};
  const keys = user.tokens || [];
  const group = groups.find(group => group.id === user.group_id);
  const controls = user.mapped ? [
    action('user', user.id, 'token', `Issue key for ${user.name}`, 'key'),
    action('user', user.id, 'edit', `Edit ${user.name}`, 'pencil'),
    action('user', user.id, 'delete', `Delete ${user.name}`, 'trash', true),
  ] : [];
  const card = element('details', { className: 'user-card', 'data-user-id': user.id }, [
    element('summary', { className: 'user-head' }, [
      element('div', { className: 'user-identity' }, [
        element('span', { className: 'expand-icon', html: iconSvg('chevron') }),
        element('span', { className: 'account-avatar', text: user.name.slice(0, 2).toUpperCase(), 'aria-hidden': 'true' }),
        element('div', { className: 'user-title' }, [
          element('strong', { text: user.name, title: user.name }),
          element('span', { text: `${user.id} · ${keys.length} ${keys.length === 1 ? 'key' : 'keys'}`, title: user.id }),
        ]),
      ]),
      element('div', { className: 'user-access' }, [
        element('span', { className: `pill${user.mapped ? '' : ' warn'}`, text: user.mapped ? user.plan : 'Unmapped', title: user.plan }),
        element('span', { className: 'group-name', text: group?.name || user.group_id || 'No group', title: group?.name || user.group_id || 'No group' }),
      ]),
      value('Requests', number(usage.recorded_requests)), value('Success', successRate(usage)),
      value('Tokens', number(Number(usage.input_tokens || 0) + Number(usage.output_tokens || 0))),
      value('Cost', money(usage.cost_usd)),
      element('div', { className: 'user-actions' }, controls),
    ]),
    element('div', { className: 'user-keys' }, keys.length
      ? keys.map(keyCard) : [element('p', { className: 'empty', text: 'No API keys' })]),
  ]);
  card.open = open;
  return card;
}

export function renderUsers(report, groups, page, sort) {
  const list = byId('userList');
  const expanded = new Set([...list.querySelectorAll('.user-card[open]')].map(card => card.dataset.userId));
  const users = filterUsers(report.data || [], byId('searchInput').value).map(user => ({
    ...user, requests: Number(user.usage?.recorded_requests || 0), spend: Number(user.usage?.cost_usd || 0), tokensCount: (user.tokens || []).length,
  }));
  const result = pageRows(sortRows(users, sort, sort === 'name' ? 'asc' : 'desc'), page);
  list.replaceChildren(...(users.length
    ? result.rows.map(user => userCard(user, groups, expanded.has(user.id)))
    : [element('p', { className: 'empty', text: 'No matching users' })]));
  byId('userPager').innerHTML = pagerHtml('users', result);
  byId('resultMeta').textContent = number(report.data?.length);
  byId('filteredMeta').textContent = users.length === report.data?.length ? '' : `${number(users.length)} matches`;
  return result.page;
}

export function renderGroups(report, groups, page) {
  const result = pageRows(sortRows(groups, 'name', 'asc'), page);
  byId('groupList').replaceChildren(...(groups.length ? result.rows.map(group => {
    const members = (report.data || []).filter(user => user.group_id === group.id).length;
    return element('article', { className: 'group-card' }, [
      element('div', { className: 'group-identity' }, [
        element('span', { className: 'account-avatar', html: iconSvg('users') }),
        element('div', {}, [element('strong', { text: group.name, title: group.name }), element('span', { className: 'group-name', text: `${members} members · ${group.id}`, title: group.id })]),
      ]),
      element('div', { className: 'group-budget' }, [value('Spent', money(group.spend_usd)), value('Budget', group.max_budget_usd ? money(group.max_budget_usd) : 'Unlimited')]),
      element('div', { className: 'group-actions' }, [
        action('group', group.id, 'edit', `Edit ${group.name}`, 'pencil'),
        action('group', group.id, 'delete', `Delete ${group.name}`, 'trash', true),
      ]),
    ]);
  }) : [element('p', { className: 'empty', text: 'No access groups' })]));
  byId('groupPager').innerHTML = pagerHtml('groups', result);
  byId('groupMeta').textContent = number(groups.length);
  return result.page;
}

function eventRow(event) {
  const status = event.status ? `HTTP ${event.status}` : `curl ${event.transport_code}`;
  const quarantine = event.opened_until ? ` · quarantined ${number(event.quarantine_seconds)}s until ${timestamp(event.opened_until)}` : '';
  return element('tr', {}, [
    element('td', { text: timestamp(event.at) }),
    element('td', {}, [element('strong', { text: event.user_name }), element('br'), element('span', { text: `${event.token_label} · ${event.token_fingerprint || 'unattributed'}` })]),
    element('td', {}, [element('strong', { text: event.requested_model }), element('br'), element('span', { text: event.request_id })]),
    element('td', {}, [element('strong', { text: event.provider_id }), element('br'), element('span', { text: `${event.upstream_model} · ${event.deployment_id}` })]),
    element('td', { className: 'reason', text: `${status} · ${event.reason}${quarantine}` }),
  ]);
}

export function renderCircuits(report, page) {
  const events = report.recent_circuit_opens || [];
  const result = pageRows(events, page);
  byId('circuitRows').replaceChildren(...(events.length ? result.rows.map(eventRow)
    : [element('tr', {}, [element('td', { className: 'empty', colspan: '5', text: 'No circuit opens in this range' })])]));
  byId('circuitPager').innerHTML = pagerHtml('circuits', result);
  byId('circuitMeta').textContent = number(events.length);
  return result.page;
}
