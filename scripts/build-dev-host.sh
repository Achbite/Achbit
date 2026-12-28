#!/usr/bin/env bash
# One debug Host and baseline for the CLI, both GUI launchers and E2E.
# Keep generated signing inputs and build variables in this process only.
set -euo pipefail
set +x
cd "$(dirname "${BASH_SOURCE[0]}")/.."
source scripts/build-readers.sh
[ -f /.dockerenv ] || { printf 'Run the development build in the project Docker container.\n' >&2; exit 1; }

target="${CARGO_TARGET_DIR:-$PWD/target}"
export CARGO_TARGET_DIR="$target"
mkdir -p "$target/debug"
native="$(cd "$target/debug" && pwd -P)"
output="$native/preinstalled"
check_destination() {
  if [[ -e "$output" || -L "$output" ]]; then
    if [[ -L "$output" || ! -f "$output/.achbit-dev" || -L "$output/.achbit-dev" ]]; then
      printf 'Refusing to replace an unmanaged preinstall directory. Use a separate CARGO_TARGET_DIR.\n' >&2
      exit 1
    fi
  fi
}
check_destination

inputs="$(mktemp -d /tmp/achbit-native.XXXXXXXX)"
stage=''
trap 'rm -rf -- "$inputs" ${stage:+"$stage"}' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
stage="$(mktemp -d "$native/.achbit-native.XXXXXXXX")"
case "$(uname -m)" in
  aarch64) platform=linux-arm64 ;;
  x86_64) platform=linux-x64 ;;
  *) printf 'Unsupported development architecture.\n' >&2; exit 1 ;;
esac
achbit_development_preinstall "$platform" "$inputs" cargo "$target/release"

achbit_build_host cargo build -p achbit-kernel-daemon "$@"
if [[ -n "${ACHBIT_PREINSTALL_SHA256:-}" ]]; then
  python3 -I -S -B scripts/preinstall.py --target "$platform" --out "$stage/preinstalled" >/dev/null
  touch "$stage/preinstalled/.achbit-dev"
fi
# Only retire a previous development output once the new build has succeeded.
check_destination
if [[ -d "$output" ]]; then mv -T -- "$output" "$stage/previous"; fi
if [[ -d "$stage/preinstalled" ]]; then
  if ! mv -T -- "$stage/preinstalled" "$output"; then
    if [[ -d "$stage/previous" ]]; then mv -T -- "$stage/previous" "$output"; fi
    exit 1
  fi
fi
