#!/usr/bin/env bash
# Run explicitly in the Debian development container. No changes to the server or desktop toolchain.
set -euo pipefail
[ -f /.dockerenv ] || { echo 'Run inside the project Docker container.' >&2; exit 1; }
case "$(uname -m)" in
  aarch64) cross=x86_64; arch=amd64; digest=f7a654acc967864f7a050ddacfaa778c7504a0eca8d2b678839c21eea47c992b ;;
  x86_64) cross=aarch64; arch=arm64; digest=24aeeec8af16c381934a6cd7d95c807a8cb2cf7df9fa40d359aa884195c4716c ;;
  *) echo 'Linux CLI packaging requires an x86_64 or aarch64 builder.' >&2; exit 2 ;;
esac
sdk="${CARGO_TARGET_DIR:-/workspace/target}/linux-cli-sdk"
mkdir -p "$sdk"
sdk="$(cd "$sdk" && pwd -P)"
tmp="$(mktemp -d "$sdk/prepare.XXXXXX")"
trap 'rm -rf -- "$tmp"' EXIT
cd "$tmp"
rustup target add "$cross-unknown-linux-gnu"
if [ ! -x "$sdk/zig/zig" ]; then
  curl -fSL --retry 3 "https://ziglang.org/download/0.14.1/zig-$(uname -m)-linux-0.14.1.tar.xz" -o zig.tar.xz
  echo "$digest  zig.tar.xz" | sha256sum -c -
  mkdir zig
  tar -xf zig.tar.xz --strip-components=1 -C zig
  mv zig "$sdk/zig"
fi
# Extract only the opposite architecture's D-Bus headers and shared library.
# Use the configured signed Debian indexes without registering a foreign architecture.
if [ ! -d "$sdk/sysroot" ]; then
  mkdir -p lists/partial
  apt=(apt-get -o "Dir::State::lists=$tmp/lists" -o "APT::Architecture=$arch")
  "${apt[@]}" update
  "${apt[@]}" download libdbus-1-dev libdbus-1-3
  for deb in ./*.deb; do dpkg-deb -x "$deb" sysroot; done
  lib="$cross-linux-gnu"
  ln -sfn "../../../lib/$lib/libdbus-1.so.3" "sysroot/usr/lib/$lib/libdbus-1.so"
  test -e "sysroot/usr/lib/$lib/libdbus-1.so"
  mv sysroot "$sdk/sysroot"
fi
