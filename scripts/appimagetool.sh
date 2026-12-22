#!/usr/bin/env bash
set -euo pipefail

version=1.9.1
arch=$(uname -m)
case "$arch" in
  aarch64) digest=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158 ;;
  x86_64)  digest=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 ;;
  *) printf 'Unsupported appimagetool architecture: %s\n' "$arch" >&2; exit 2 ;;
esac

cache="${CARGO_TARGET_DIR:-/workspace/target}/appimagetool/$version"
asset="appimagetool-$arch.AppImage"
tool="$cache/$asset"
url="https://github.com/AppImage/appimagetool/releases/download/$version/$asset"

verified() {
  [[ -f "$1" ]] && printf '%s  %s\n' "$digest" "$1" | sha256sum --check --status -
}

download() {
  # curl's built-in retries discard bytes received since the last resume point.
  local attempt status
  printf 'Downloading %s (version %s)\n' "$asset" "$version" >&2
  for attempt in 1 2 3; do
    if curl --fail --location --silent --show-error --proto '=https' --proto-redir '=https' \
        --connect-timeout 15 --speed-limit 1 --speed-time 45 --max-time 600 \
        --continue-at - --output "$tool.part" "$url"; then
      break
    else
      status=$?
    fi
    # A server that rejects byte ranges needs a fresh request.
    if [[ $status == 33 ]]; then rm -f -- "$tool.part"; fi
    if [[ $attempt == 3 ]]; then return "$status"; fi
    sleep "$attempt"
  done
  if ! verified "$tool.part"; then
    printf 'SHA-256 mismatch for %s %s\n' "$asset" "$version" >&2
    rm -f -- "$tool.part"
    return 1
  fi
}

mkdir -p "$cache"
# Keep the lock through exec. Concurrent extractions share an AppImage temp directory.
exec 9>"$tool.lock"
flock 9
if ! verified "$tool"; then
  if ! verified "$tool.part"; then download; fi
  chmod 0755 "$tool.part"
  mv -fT -- "$tool.part" "$tool"
elif [[ ! -x "$tool" ]]; then
  chmod 0755 "$tool"
fi

# Extraction mode works without FUSE in Docker.
exec "$tool" --appimage-extract-and-run "$@"
