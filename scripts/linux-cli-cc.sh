#!/usr/bin/env bash
# cc-rs may append its Rust target triple. Always use the glibc-pinned target.
set -eu
args=()
for arg; do
  if [[ "$arg" != "--target=$ACHBIT_CLI_MACHINE-unknown-linux-gnu" ]]; then
    args+=("$arg")
  fi
done
exec zig cc -target "$ACHBIT_CLI_MACHINE-linux-gnu.2.28" -fno-sanitize=all "${args[@]}"
