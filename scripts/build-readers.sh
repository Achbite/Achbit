#!/usr/bin/env bash
# Match the Host's compile-time reader declarations. Only the literal 0 opts out.
# Keep default Cargo arguments intact, including on macOS system Bash.
achbit_build_host() {
  if [[ ${ACHBIT_BUNDLED_PDF:-1} == 0 || ${ACHBIT_BUNDLED_ARXIV:-1} == 0 ]]; then
    set -- "$@" --no-default-features
    if [[ ${ACHBIT_BUNDLED_PDF:-1} != 0 ]]; then set -- "$@" --features achbit-first-party-tools/bundled-pdf; fi
    if [[ ${ACHBIT_BUNDLED_ARXIV:-1} != 0 ]]; then set -- "$@" --features achbit-first-party-tools/bundled-arxiv; fi
  fi
  "$@"
}
