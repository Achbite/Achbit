#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../.."
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
# Link the same send guard and layout ABI that the native app uses.
rustc --edition=2021 --crate-type staticlib -O \
    shells/achbit-gui/src-tauri/src/desktop_pet/quick/surface/controls.rs -o "$scratch/libcontrols.a"
clang -fobjc-arc -framework Cocoa -framework QuartzCore scripts/tests/macos-pet-quick.m \
    "$scratch/libcontrols.a" -o "$scratch/pet-check"
"$scratch/pet-check"
