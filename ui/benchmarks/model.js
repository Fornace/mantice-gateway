export const TERMINAL_STATUSES = new Set(['succeeded', 'failed']);
export const MAX_POLL_ATTEMPTS = 120;
export const POLL_INTERVAL_MS = 1000;

export function isTerminal(run) {
  return TERMINAL_STATUSES.has(run?.status);
}

export function listUrl(includeArchived) {
  return includeArchived
    ? '/admin/benchmarks/runs?include_archived=true'
    : '/admin/benchmarks/runs';
}

export function rerunUrl(id) {
  return `/admin/benchmarks/runs/${encodeURIComponent(id)}/rerun`;
}

export function archiveAction(run) {
  const root = `/admin/benchmarks/runs/${encodeURIComponent(run.id)}`;
  return run.archived
    ? { label: 'Restore', method: 'POST', path: `${root}/restore` }
    : { label: 'Archive', method: 'DELETE', path: root };
}

export function shouldPoll(run, attempts, maximum = MAX_POLL_ATTEMPTS) {
  return !isTerminal(run) && attempts < maximum;
}

export function resultText(run) {
  const result = run?.result == null ? '' : JSON.stringify(run.result, null, 2);
  if (run?.error && result) return `${run.error}\n\nPartial result:\n${result}`;
  return run?.error || result || 'No result recorded.';
}
