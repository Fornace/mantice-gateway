export const PAGE_SIZE = 10;

const value = (row, key) => row?.[key] ?? '';

export function sortRows(rows, key, direction = 'asc') {
  const sign = direction === 'desc' ? -1 : 1;
  return rows.map((row, index) => ({ row, index })).sort((left, right) => {
    const a = value(left.row, key);
    const b = value(right.row, key);
    const compared = typeof a === 'number' && typeof b === 'number'
      ? a - b
      : String(a).localeCompare(String(b), undefined, { numeric: true, sensitivity: 'base' });
    return compared * sign || left.index - right.index;
  }).map(item => item.row);
}

export function pageRows(rows, requestedPage, pageSize = PAGE_SIZE) {
  const pages = Math.max(1, Math.ceil(rows.length / pageSize));
  const page = Math.min(Math.max(1, Number(requestedPage) || 1), pages);
  return { rows: rows.slice((page - 1) * pageSize, page * pageSize), page, pages, total: rows.length };
}

export function filterRows(rows, query, keys) {
  const needle = String(query || '').trim().toLocaleLowerCase();
  if (!needle) return rows;
  return rows.filter(row => keys.some(key => String(value(row, key)).toLocaleLowerCase().includes(needle)));
}

export function changeSort(state, key, textKeys = []) {
  if (state.key === key) state.direction = state.direction === 'desc' ? 'asc' : 'desc';
  else {
    state.key = key;
    state.direction = textKeys.includes(key) ? 'asc' : 'desc';
  }
  state.page = 1;
}

export function pagerHtml(name, result, label = 'pages') {
  if (result.pages <= 1) return `<span>${result.total}</span>`;
  return `<button type="button" data-table="${name}" data-page="${result.page - 1}" ${result.page === 1 ? 'disabled' : ''} aria-label="Previous page">←</button>
    <span>${result.page} / ${result.pages} · ${result.total}</span>
    <button type="button" data-table="${name}" data-page="${result.page + 1}" ${result.page === result.pages ? 'disabled' : ''} aria-label="Next ${label}">→</button>`;
}
