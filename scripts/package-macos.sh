#!/usr/bin/env bash
# Darwin compilation only; build.sh supplies this invocation's Docker-built resources.
set -euo pipefail
ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd -P)"
cd "$ROOT_DIR"
source "$ROOT_DIR/scripts/build-readers.sh"
[ "$(uname -s)/$(uname -m)" = Darwin/arm64 ] || { printf 'macOS native packaging requires a Darwin/arm64 executor. Use build.sh to select the host bridge.\n' >&2; exit 1; }
CARGO="${ACHBIT_MACOS_CARGO:-$(command -v cargo || printf '%s/bin/cargo' "${CARGO_HOME:-$HOME/.cargo}")}"
runtime_only=0
if [ "${1:-}" = --runtime ]; then runtime_only=1; shift; fi
command -v "$CARGO" >/dev/null || { printf 'Set ACHBIT_MACOS_CARGO to the installed cargo executable.\n' >&2; exit 1; }
# A TUI-only native component for isolated verification or subsequent assembly.
# Full App assembly below remains the owner of package signing and publication.
if [ "${1:-}" = --tui ]; then
  [ "$#" -eq 2 ] || exit 2
  export CARGO_TARGET_DIR="${ACHBIT_MACOS_CARGO_TARGET_DIR:-$ROOT_DIR/target/macos-arm64}"
  "$CARGO" build --release -p achbit-tui
  mkdir -p "$2"
  cp "$CARGO_TARGET_DIR/release/achbit-tui" "$2/achbit-tui"
  exit 0
fi
if [ "${1:-}" = --computer-use ]; then
  [ "$#" -eq 2 ] || exit 2
  export CARGO_TARGET_DIR="${ACHBIT_MACOS_CARGO_TARGET_DIR:-$ROOT_DIR/target/macos-arm64}"
  python3 scripts/macos_signing.py --check-private-key
  "$CARGO" build --release -p achbit-computer-use
  python3 scripts/computer_use_package.py --native "$CARGO_TARGET_DIR/release" --output "$2/macos-arm64"
  exit 0
fi
for tool in xcrun codesign strip python3; do command -v "$tool" >/dev/null; done
if [ "$runtime_only" -eq 0 ] && [ "${ACHBIT_BUILD_KIND:-normal}" != debug ]; then command -v pkgbuild >/dev/null; command -v productbuild >/dev/null; fi
xcrun --find clang >/dev/null
xcrun --sdk macosx --show-sdk-path >/dev/null
NODE="${ACHBIT_MACOS_NODE_BIN:-$(command -v node || true)}"
[ -x "$NODE" ] || { printf 'Set ACHBIT_MACOS_NODE_BIN to the installed Node runtime.\n' >&2; exit 1; }
# Match the Node engines of the bundled chrome-devtools-mcp.
node_version="$("$NODE" --version)"
if [[ ! "$node_version" =~ ^v([0-9]+)\.([0-9]+)\.[0-9]+$ ]] \
    || ! (( (BASH_REMATCH[1] == 20 && BASH_REMATCH[2] >= 19) \
         || (BASH_REMATCH[1] == 22 && BASH_REMATCH[2] >= 12) || BASH_REMATCH[1] >= 23 )); then
  printf 'Unsupported Node version %s. Set ACHBIT_MACOS_NODE_BIN to Node ^20.19.0, ^22.12.0 or >=23.\n' "$node_version" >&2
  exit 1
fi
NODE_LICENSE="${ACHBIT_MACOS_NODE_LICENSE:-$(python3 -c 'from pathlib import Path; import sys; print(Path(sys.argv[1]).resolve().parent.parent / "LICENSE")' "$NODE")}"
[ -f "$NODE_LICENSE" ] || { printf 'Node license missing: %s\n' "$NODE_LICENSE" >&2; exit 1; }
if [ "${1:-}" = --check ]; then
  python3 scripts/macos_signing.py --check-private-key
  exit 0
fi
python3 scripts/macos_signing.py
[ "$#" -eq 2 ] || { printf 'Use build.sh --stage package-macos; shared assets are supplied by that invocation.\n' >&2; exit 2; }
SHARED="$1"
OUTPUT="$2"
TAURI_CONFIG="$(python3 scripts/package-updates.py config)"
export TAURI_CONFIG
export CARGO_TARGET_DIR="${ACHBIT_MACOS_CARGO_TARGET_DIR:-$ROOT_DIR/target/macos-arm64}"
cargo_args=(build --release)
gui_args=(build --release)
if [ "${ACHBIT_BUILD_KIND:-normal}" = debug ]; then
  cargo_args+=(--features achbit-kernel-daemon/debug-control,achbit-cli/debug-control)
  gui_args+=(--features debug-control)
  # Darwin-only callback regression; never link the stand-in streams into the App.
  stop_test="$(dirname "$SHARED")/sharing-stop-test"
  xcrun clang -fobjc-arc -fmodules -mmacosx-version-min=15.2 plugins/computer-use/native/tests/sharing-stop.m \
    -framework ScreenCaptureKit -framework AppKit -framework CoreMedia -framework CoreImage -framework CoreVideo -o "$stop_test"
  "$stop_test"
  "$CARGO" test --release -p achbit-host-connection --lib computer_use::macos_image::tests
fi
STAGE="$(mktemp -d "$(dirname "$SHARED")/macos-arm64.XXXXXX")"
inputs=''
trap 'rm -rf -- "$STAGE" ${inputs:+"$inputs"}' EXIT
if [ "$runtime_only" -eq 1 ] || [ "${ACHBIT_BUILD_KIND:-normal}" = debug ]; then
  inputs="$(mktemp -d /tmp/achbit-native.XXXXXXXX)"
  achbit_development_preinstall macos-arm64 "$inputs" "$CARGO" "$CARGO_TARGET_DIR/release"
elif [[ -n "${ACHBIT_DEV_PREINSTALL:-}" ]]; then
  printf 'Local plugin inputs cannot supply a macOS distribution.\n' >&2
  exit 1
fi
achbit_build_host "$CARGO" "${cargo_args[@]}" -p achbit-kernel-daemon -p achbit-host-web -p achbit-cli -p achbit-tui -p achbit-computer-use
"$CARGO" "${gui_args[@]}" --manifest-path "$ROOT_DIR/shells/achbit-gui/src-tauri/Cargo.toml"
python3 scripts/package-runtime.py assemble --root "$ROOT_DIR" --platform macos-arm64 --stage "$STAGE" --shared "$SHARED" --native "$CARGO_TARGET_DIR/release" --node "$NODE" --node-license "$NODE_LICENSE"
if [ "$runtime_only" -eq 1 ]; then
  python3 scripts/package-runtime.py publish "$STAGE" "$OUTPUT/macos-arm64"
  exit 0
fi
VERSION="$(python3 scripts/package-updates.py version)"
product=Achbit
[ "${ACHBIT_BUILD_KIND:-normal}" != debug ] || product=Achbit-Debug
python3 scripts/package-updates.py macos "$STAGE/$product.app" "$OUTPUT/$product-$VERSION-macos-arm64.app.tar.gz"
if [ "${ACHBIT_BUILD_KIND:-normal}" = debug ]; then
  python3 scripts/package-runtime.py publish "$STAGE" "$OUTPUT/macos-arm64" "$OUTPUT/Achbit-Debug-$VERSION-macos-arm64.tar.gz"
else
  INSTALLER="$(dirname "$SHARED")/Achbit-$VERSION-macos-arm64.pkg"
  python3 scripts/package-installers.py macos-arm64 "$STAGE" "$INSTALLER"
  python3 scripts/package-runtime.py publish "$STAGE" "$OUTPUT/macos-arm64" "$OUTPUT/Achbit-$VERSION-macos-arm64.tar.gz" --installer "$INSTALLER"
fi
