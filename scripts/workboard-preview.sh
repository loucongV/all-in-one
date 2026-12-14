#!/usr/bin/env bash
# Run the current source against an isolated AIO store, without restarting the daily daemon.
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
export AIO_HOME="${AIO_PREVIEW_HOME:-$HOME/.aio-workboard-preview}"
export AIO_WEB_DIR="$root/desktop/dist"
export AIO_LISTEN="127.0.0.1:0"
unset AIO_TOKEN AIO_SOCK_PATH AIO_RUN_ID AIO_TASK_ID AIO_TASK_DIR AIO_ARTIFACTS_DIR
bin="$root/dist/aio-workboard"
if [[ -f "$HOME/.aio/state.json" && "$HOME/.aio" -ef "$AIO_HOME" ]]; then
  echo "请指定独立的 AIO_PREVIEW_HOME" >&2
  exit 1
fi
if [[ "${1:-}" == stop ]]; then
  exec "$bin" stop
fi
if [[ "${1:-}" == build || ! -x "$bin" || ! -f "$AIO_WEB_DIR/index.html" ]]; then
  (cd desktop && pnpm build:web)
  mkdir -p dist
  go build -trimpath -o "$bin" ./cmd/aio
  if [[ "${1:-}" == build ]]; then exit 0; fi
fi
exec "$bin" web "$@"
