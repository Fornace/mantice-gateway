/* Pure table helpers shared by the Usage renderers and their smoke tests. */

const value = (row, key) => row[key] ?? '';

export function sortRows(rows, key, direction = 'desc') {
  const multiplier = direction === 'asc' ? 1 : -1;
  return rows.slice().sort((left, right) => {
    const a = value(left, key);
    const b = value(right, key);
    if (typeof a === 'number' && typeof b === 'number') return (a - b) * multiplier;
    return String(a).localeCompare(String(b), undefined, {
      numeric: true,
      sensitivity: 'base',
    }) * multiplier;
  });
}

export function pageRows(rows, requestedPage, pageSize = 10) {
  const pages = Math.max(1, Math.ceil(rows.length / pageSize));
  const page = Math.min(Math.max(1, requestedPage), pages);
  const start = (page - 1) * pageSize;
  return { page, pages, total: rows.length, rows: rows.slice(start, start + pageSize) };
}

export function filterTokens(rows, query) {
  const needle = String(query || '').trim().toLocaleLowerCase();
  if (!needle) return rows.slice();
  return rows.filter(token => [token.label, token.fingerprint, token.user_id]
    .some(field => String(field || '').toLocaleLowerCase().includes(needle)));
}

export function filterModels(rows, query) {
  const needle = String(query || '').trim().toLocaleLowerCase();
  if (!needle) return rows.slice();
  return rows.filter(row => [row.id, row.model, row.provider_id]
    .some(field => String(field || '').toLocaleLowerCase().includes(needle)));
}
