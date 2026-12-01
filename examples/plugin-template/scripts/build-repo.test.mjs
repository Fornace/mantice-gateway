import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

test('artifact URLs keep the final segment of a slashless release URL', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'mantice-build-repo-'));
  try {
    const artifact = join(dir, 'example binary');
    await writeFile(artifact, 'release fixture');
    execFileSync(process.execPath, [fileURLToPath(new URL('./build-repo.mjs', import.meta.url)),
      '--out', dir, '--release-url', 'https://example.org/releases/v1.2.3', '--artifact', `linux-x86_64=${artifact}`]);
    const repo = JSON.parse(await readFile(join(dir, 'mantice-repo.json'), 'utf8'));
    assert.equal(repo.plugins[0].runtime.binaries['linux-x86_64'].url,
      'https://example.org/releases/v1.2.3/example%20binary');
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
