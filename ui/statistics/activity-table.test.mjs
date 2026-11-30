import test from 'node:test';
import assert from 'node:assert/strict';
import { quarantineReason } from './activity-table.js';

test('quarantine reasons prefer the provider message over a raw JSON envelope', () => {
  const reason = JSON.stringify({ error: { message: 'Usage limit reached', code: 'quota' } });
  assert.equal(quarantineReason(reason), 'Usage limit reached');
  assert.equal(quarantineReason('Transport failed'), 'Transport failed');
});
