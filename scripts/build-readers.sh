#!/usr/bin/env bash
# Preserve the default Cargo invocation when no plugin policy is requested.
achbit_build_host() {
  if [[ -n "${!ACHBIT_BUNDLED_*}" || -n "${ACHBIT_MARKET_PUBLIC_KEY+x}${ACHBIT_NATIVE_PUBLIC_KEY+x}${ACHBIT_PDF_PUBLIC_KEY+x}" ]]; then
    python3 "$(dirname "${BASH_SOURCE[0]}")/native_plugins.py" "$@"
  else
    "$@"
  fi
}
