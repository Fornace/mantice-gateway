import test from 'node:test';
import assert from 'node:assert/strict';
import { changeSort, filterRows, pageRows, sortRows } from './data-table.js';

const rows = Array.from({ length: 23 }, (_, index) => ({ name: `row-${index + 1}`, count: 23 - index }));

test('sortRows orders numbers and text without changing input', () => {
  assert.deepEqual(sortRows(rows, 'count', 'asc').slice(0, 2).map(row => row.count), [1, 2]);
  assert.equal(rows[0].count, 23);
  assert.deepEqual(sortRows([{ name: 'b' }, { name: 'A' }], 'name').map(row => row.name), ['A', 'b']);
});

test('pageRows clamps pages and uses ten rows by default', () => {
  assert.equal(pageRows(rows, 2).rows.length, 10);
  assert.deepEqual(pageRows(rows, 99), { rows: rows.slice(20), page: 3, pages: 3, total: 23 });
});

test('filterRows and changeSort reset navigation predictably', () => {
  assert.deepEqual(filterRows(rows, 'ROW-2', ['name']).map(row => row.name), ['row-2', 'row-20', 'row-21', 'row-22', 'row-23']);
  const state = { key: 'count', direction: 'desc', page: 3 };
  changeSort(state, 'name', ['name']);
  assert.deepEqual(state, { key: 'name', direction: 'asc', page: 1 });
});
