import assert from 'node:assert/strict';
import test from 'node:test';
import { filterModels, filterTokens, pageRows, sortRows } from './table.js';

test('sortRows handles numeric and label columns in either direction', () => {
  const rows = [{ label: 'Zulu', spend: 2 }, { label: 'alpha', spend: 10 }];
  assert.deepEqual(sortRows(rows, 'spend', 'desc').map(row => row.spend), [10, 2]);
  assert.deepEqual(sortRows(rows, 'label', 'asc').map(row => row.label), ['alpha', 'Zulu']);
});

test('pageRows bounds page numbers and limits visible rows', () => {
  const rows = Array.from({ length: 23 }, (_, index) => index + 1);
  assert.deepEqual(pageRows(rows, 2, 10), { page: 2, pages: 3, total: 23, rows: rows.slice(10, 20) });
  assert.equal(pageRows(rows, 99, 10).page, 3);
});

test('filterTokens searches labels, owners and fingerprints without case sensitivity', () => {
  const rows = [
    { label: 'Pi Primary', user_id: 'francesco', fingerprint: '34e9d670e708' },
    { label: 'Worker', user_id: 'project-waynode', fingerprint: 'abc123' },
  ];
  assert.equal(filterTokens(rows, 'PI PRI').length, 1);
  assert.equal(filterTokens(rows, 'FRANCESCO').length, 1);
  assert.equal(filterTokens(rows, '34e9').length, 1);
});

test('filterModels searches id, model and provider_id', () => {
  const rows = [
    { id: 'dep-1', model: 'gpt-4o', provider_id: 'openai' },
    { id: 'dep-2', model: 'claude-3-5-sonnet', provider_id: 'anthropic' },
  ];
  assert.equal(filterModels(rows, 'gpt').length, 1);
  assert.equal(filterModels(rows, 'anthropic').length, 1);
  assert.equal(filterModels(rows, 'dep-1').length, 1);
});
