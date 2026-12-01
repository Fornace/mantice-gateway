#!/usr/bin/env bash
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$repo_root"
export PATH="$HOME/.cargo/bin:/usr/local/bin:/usr/bin:/bin:$PATH"
shopt -s nullglob
log() { printf 'CI: %s\n' "$*"; }

log 'line limit'
node tools/check-line-limit.mjs

log 'format'
cargo fmt --all --check

log 'JavaScript syntax'
printf '%s\0' ui/*/*.js ui/*/*.mjs tools/*.mjs | xargs -0 -P 8 -n 1 node --check

log 'lint'
cargo clippy --all-targets --locked -- -D warnings

log 'tests'
cargo test --locked
node --test examples/plugin-template/scripts/build-repo.test.mjs ui/console/adapters.test.mjs ui/routing/render-arena.test.mjs \
  ui/shared/data-table.test.mjs ui/statistics/activity-table.test.mjs ui/usage/table.test.mjs

log 'DONE: all checks passed'
