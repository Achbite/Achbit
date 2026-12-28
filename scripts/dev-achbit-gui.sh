#!/usr/bin/env bash
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT_DIR"
source "$ROOT_DIR/scripts/build-readers.sh"
[ -f /.dockerenv ] || { printf 'Run native development in the project Docker container.\n' >&2; exit 1; }
bash build.sh --stage ui
bash scripts/build-dev-host.sh -p achbit-host-web
NATIVE="$(cd "${CARGO_TARGET_DIR:-$ROOT_DIR/target}/debug" && pwd -P)"
export ACHBIT_KERNEL_DAEMON_BIN="$NATIVE/achbit-kernel-daemon"
export ACHBIT_HOST_WEB_BIN="$NATIVE/achbit-host-web"
export ACHBIT_CLIENT_DIST="$ROOT_DIR/userspace/gui/dist-achbit-gui"
export ACHBIT_SESSION_BRIDGE="$ROOT_DIR/userspace/session-core/dist/sessionServiceBridge.js"
export ACHBIT_NODE="$(command -v node)"
if [ -z "${ACHBIT_RUNTIME_DIR:-}" ]; then
  # The shared Host keeps resolving guides after the GUI exits.
  export ACHBIT_RUNTIME_DIR="$NATIVE/achbit-dev-guides"
  (
    stage="$(mktemp -d "$NATIVE/.achbit-guides.XXXXXX")"
    trap 'rm -rf -- "$stage"' EXIT
    python3 -I -S -B scripts/package-runtime.py guides "$ROOT_DIR" "$stage"
    achbit_stage_development_plugins "$NATIVE" "$stage"
    python3 -I -S -B scripts/package-runtime.py publish "$stage" "$ACHBIT_RUNTIME_DIR"
  )
fi
exec pnpm --filter @achbit/achbit-gui-shell tauri:dev
