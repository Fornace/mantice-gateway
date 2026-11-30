import assert from 'node:assert/strict';
import test from 'node:test';
import { adapterDetail, adapterPresentation, waitForAdapterRun } from './adapters.js';

test('adapter presentation distinguishes missing, invalid, and ready contracts', () => {
  assert.deepEqual(adapterPresentation({ status: 'missing' }), {
    className: 'off', label: 'missing', action: 'Build',
  });
  assert.deepEqual(adapterPresentation({ status: 'invalid' }), {
    className: 'bad', label: 'invalid', action: 'Retest and rebuild',
  });
  assert.deepEqual(adapterPresentation({ status: 'ready' }), {
    className: 'ok', label: 'ready', action: 'Retest and rebuild',
  });
  assert.deepEqual(adapterPresentation({ status: 'ready', actionable: false }), {
    className: 'off', label: 'unavailable', action: null,
  });
});

test('adapter detail exposes routing limitations', () => {
  assert.equal(adapterDetail({ status: 'missing' }), 'pass-through');
  assert.equal(adapterDetail({ status: 'ready', actionable: false, actionability_reason: 'credential missing' }), 'credential missing');
  assert.equal(adapterDetail({
    status: 'ready',
    adapter: {
      capabilities: { buffered: false, streaming: true, tools: false },
      reason: 'validated against the live wire',
    },
  }), 'streaming only · no tools: validated against the live wire');
});

test('adapter runs poll durable status and return the verified result', async () => {
  const statuses = [
    { status: 'queued' },
    { status: 'executing' },
    { status: 'succeeded', result: { ok: true } },
  ];
  const result = await waitForAdapterRun('/admin/model-adapters/runs/example', async () => statuses.shift(), 0);
  assert.deepEqual(result, { ok: true });
});

test('adapter polling stops at its bound and rejects unknown states', async () => {
  await assert.rejects(
    waitForAdapterRun('/run', async () => ({ status: 'executing' }), 0, 2),
    /still active after the polling limit/,
  );
  await assert.rejects(
    waitForAdapterRun('/run', async () => ({ status: 'lost' }), 0, 2),
    /unexpected status: lost/,
  );
});
