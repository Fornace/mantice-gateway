#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';

const root = process.cwd();
const ignored = new Set(['.git', '_tmp', 'target', 'node_modules', 'graphify-out', 'artifacts']);
const failures = [];

function walk(directory) {
  for (const entry of fs.readdirSync(directory, { withFileTypes: true })) {
    if (ignored.has(entry.name)) continue;
    const absolute = path.join(directory, entry.name);
    if (entry.isDirectory()) {
      walk(absolute);
      continue;
    }
    if (!entry.isFile()) continue;
    const bytes = fs.readFileSync(absolute);
    if (bytes.includes(0)) continue;
    const lines = bytes.length ? bytes.toString('utf8').split('\n').length - 1 : 0;
    if (lines > 400) failures.push({ file: path.relative(root, absolute), lines });
  }
}

walk(root);
if (failures.length) {
  failures.sort((left, right) => right.lines - left.lines);
  for (const failure of failures) console.error(`${failure.lines}\t${failure.file}`);
  process.exit(1);
}
console.log('line-limit: all project files are <= 400 physical lines');
