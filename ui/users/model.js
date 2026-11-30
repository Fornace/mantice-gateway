export function number(value) {
  return new Intl.NumberFormat().format(Number(value || 0));
}

export function money(value) {
  return `$${Number(value || 0).toFixed(4)}`;
}

export function timestamp(value) {
  return value ? new Date(Number(value) * 1000).toLocaleString() : 'Never';
}

export function successRate(usage = {}) {
  const requests = Number(usage.recorded_requests || 0);
  return requests ? `${Math.round(Number(usage.successes || 0) / requests * 100)}%` : '—';
}

export function sortedCounts(counts = {}, limit = 3) {
  return Object.entries(counts)
    .sort((left, right) => right[1] - left[1] || left[0].localeCompare(right[0]))
    .slice(0, limit);
}

export function searchable(user) {
  return [
    user.id, user.name, user.plan, user.group_id,
    ...(user.tokens || []).flatMap(token => [
      token.label, token.fingerprint,
      ...Object.keys(token.usage?.model_requests || {}),
      ...Object.keys(token.usage?.provider_requests || {}),
      ...Object.keys(token.usage?.circuit_reasons || {}),
    ]),
  ].join(' ').toLocaleLowerCase();
}

export function filterUsers(users, query) {
  const normalized = String(query || '').trim().toLocaleLowerCase();
  return normalized ? users.filter(user => searchable(user).includes(normalized)) : users;
}

export function circuitOpenCount(report) {
  const mapped = (report.data || []).reduce(
    (sum, user) => sum + Number(user.usage?.circuit_open_events || 0), 0,
  );
  const unattributed = Number(report.unattributed?.circuit_open_events || 0);
  const retired = (report.retired_or_unknown_tokens || []).reduce(
    (sum, token) => sum + Number(token.usage?.circuit_open_events || 0), 0,
  );
  return mapped + unattributed + retired;
}
