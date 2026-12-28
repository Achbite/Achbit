#!/usr/bin/env bash
achbit_no_preinstall() {
  [[ ${ACHBIT_BUNDLED_PLUGINS:-} == none ]] ||
    [[ ${ACHBIT_BUNDLED_PDF:-1} == 0 && ${ACHBIT_BUNDLED_ARXIV:-1} == 0 &&
       ${ACHBIT_BUNDLED_DOCUMENTS:-1} == 0 && ${ACHBIT_BUNDLED_GITHUB:-1} == 0 ]]
}

# Only development entrypoints may create local inputs. The caller owns the
# temporary directory for the lifetime of this Host compilation and assembly.
achbit_development_preinstall() {
  local target="$1" inputs="$2" cargo="$3" native="$4"
  achbit_preinstall_target="$target"
  if achbit_no_preinstall; then
    unset ACHBIT_DEV_PREINSTALL ACHBIT_PREINSTALL_DIR ACHBIT_PREINSTALL_SHA256
    return
  fi
  [[ -z "${ACHBIT_PREINSTALL_DIR:-}" ]] || return 0
  TMPDIR="$inputs" python3 -I -S -B scripts/dev-preinstall.py --output "$inputs/desktop" --target "$target" \
    --bin-dir "$native" --cargo "$cargo" || return
  source "$inputs/desktop/preinstall.env"
}

# Bind the Host to the same verified input as the assembly step.
achbit_prepare_preinstall() {
  local scripts
  scripts="$(dirname "${BASH_SOURCE[0]}")"
  unset ACHBIT_BWRAP_SHA256
  if achbit_no_preinstall; then unset ACHBIT_PREINSTALL_SHA256; return; fi
  if [[ -n "${ACHBIT_PREINSTALL_DIR:-}" ]]; then
    local digest
    digest="$(python3 -I -S -B "$scripts/preinstall.py" --digest --target "${achbit_preinstall_target:-linux-arm64}")" || return
    if [[ -n "${ACHBIT_PREINSTALL_SHA256:-}" && "$digest" != "$ACHBIT_PREINSTALL_SHA256" ]]; then
      echo 'Desktop release differs from the locked preinstall' >&2
      return 1
    fi
    export ACHBIT_PREINSTALL_SHA256="$digest"
  fi
  if [[ "$(uname -s)" == Linux ]] && command -v bwrap >/dev/null; then
    ACHBIT_BWRAP_SHA256="$(sha256sum "$(command -v bwrap)" | cut -d' ' -f1)"
    export ACHBIT_BWRAP_SHA256
  fi
}

achbit_build_host() {
  achbit_prepare_preinstall || return
  python3 "$(dirname "${BASH_SOURCE[0]}")/native_plugins.py" "$@"
}

# GUI guide directories have a different lifetime from the debug Host. Use
# its staged baseline even when starting Vite with ACHBIT_DEV_SKIP_BUILD=1.
achbit_stage_development_plugins() {
  local native="$1" resources="$2"
  if [[ -d "$native/preinstalled" && ! -L "$native/preinstalled" ]]; then
    # Pin this running GUI to its exact files if another developer build replaces them.
    cp -al -- "$native/preinstalled" "$resources/preinstalled"
  elif ! achbit_no_preinstall; then
    printf 'Missing debug preinstall. Run pnpm dev:kernel:build-only first.\n' >&2
    return 1
  fi
}
