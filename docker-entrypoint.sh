#!/bin/sh
set -eu

DATA_DIR="$(dirname "${DATABASE_PATH:-/data/gateway.db}")"
BATCH_DIR="${MANTICE_BATCH_FILES_DIR:-$DATA_DIR/batch-files}"
mkdir -p "$DATA_DIR" "$BATCH_DIR"

if [ "$(id -u)" = "0" ]; then
  GW_UID="$(id -u gateway)"
  GW_GID="$(id -g gateway)"
  chown -R "$GW_UID:$GW_GID" "$DATA_DIR" "$BATCH_DIR"
  exec setpriv --reuid="$GW_UID" --regid="$GW_GID" --init-groups /usr/local/bin/mantice "$@"
fi

exec /usr/local/bin/mantice "$@"
