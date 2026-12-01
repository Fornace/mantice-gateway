#!/usr/bin/env node
import { createReadStream } from 'node:fs';
import { mkdir, writeFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { basename, resolve } from 'node:path';

const opts = new Map();
const artifacts = [];
for (let i = 2; i < process.argv.length; i += 2) {
  const [key, value] = process.argv.slice(i, i + 2);
  if (!value || !['--artifact', '--out', '--repo-url', '--release-url', '--remote-url', '--gateway', '--image', '--version'].includes(key)) {
    throw new Error(`Unknown or incomplete option: ${key}`);
  }
  if (key === '--artifact') artifacts.push(value);
  else opts.set(key, value);
}
const out = resolve(opts.get('--out') || 'dist');
const repoUrl = new URL(opts.get('--repo-url') || 'http://127.0.0.1:8787/mantice-repo.json');
const release = new URL(opts.get('--release-url') || '.', repoUrl);
if (!release.pathname.endsWith('/')) release.pathname += '/';
const gateway = new URL('/providers', opts.get('--gateway') || 'http://127.0.0.1:8080');
const remote = opts.get('--remote-url') || (artifacts.length || opts.has('--image') ? '' : repoUrl.origin);
const runtime = {};
if (remote) runtime.remoteUrl = new URL(remote).href.replace(/\/$/, '');
if (opts.has('--image')) runtime.oci = { image: opts.get('--image') };
for (const artifact of artifacts) {
  // --artifact platform=/path/to/binary or platform=/path/to/archive.tar.gz:entry
  const [, platform, path, entry] = /^(linux-x86_64|linux-aarch64|macos-x86_64|macos-aarch64)=([^:]+)(?::([^:]+))?$/.exec(artifact) || [];
  if (!path || (/\.(tar\.gz|tgz)$/.test(path) && !entry)) throw new Error(`Invalid artifact: ${artifact}`);
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  runtime.binaries ||= {};
  if (runtime.binaries[platform]) throw new Error(`Duplicate artifact for ${platform}`);
  runtime.binaries[platform] = { url: new URL(encodeURIComponent(basename(path)), release).href,
    sha256: hash.digest('hex'), ...(entry && { entry }) };
}
const manifest = { schemaVersion: 1, id: 'template', name: 'Echo Plugin',
  description: 'Mantice Plugin Server template.', homepage: new URL('.', repoUrl).href,
  plugins: [{ id: 'template', name: 'Echo Plugin', version: opts.get('--version') || '1.0.0',
    description: 'Echoes the last user message.', icon: '', capabilities: ['models', 'auth', 'quotas', 'execute', 'admin', 'ui'],
    providerTypes: [{ id: 'template_echo', name: 'Echo Plugin', authMode: 'interactive',
      supportsShapes: ['openai_chat', 'openai_responses', 'anthropic_messages'] }], runtime }] };
gateway.searchParams.set('addRepo', repoUrl.href);
const escape = text => text.replaceAll('&', '&amp;').replaceAll('"', '&quot;').replaceAll('<', '&lt;').replaceAll('>', '&gt;');
await mkdir(out, { recursive: true });
await writeFile(resolve(out, 'mantice-repo.json'), `${JSON.stringify(manifest, null, 2)}\n`);
await writeFile(resolve(out, 'index.html'), `<!doctype html>
<html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="icon" href="data:,"><title>Echo Plugin</title>
<style>body{color:#172126;background:#f5f7f6;font:16px/1.5 system-ui,sans-serif;margin:12vh auto;padding:0 20px;max-width:36rem}h1{line-height:1.15}a{display:inline-block;background:#174b3a;color:white;font-weight:600;padding:10px 16px;border-radius:6px}label{display:block;margin:28px 0 6px}input{box-sizing:border-box;width:100%;padding:10px;border:1px solid #53675c;border-radius:6px;font:inherit;color:inherit;background:white}</style>
<main><h1>Echo Plugin</h1><p>Echo the last user message in Mantice.</p>
<a href="${escape(gateway.href)}">Add to Mantice</a>
<label for="repo">Repository URL</label><input id="repo" type="url" readonly value="${escape(repoUrl.href)}"></main></html>\n`);
console.log(`Wrote ${out}/mantice-repo.json and index.html (${artifacts.length} hashed artifacts)`);
