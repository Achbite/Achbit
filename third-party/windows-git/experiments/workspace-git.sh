#!/usr/bin/bash
# Only on the private, offline MSYS search path. Native Git cannot chdir
# back to a read-only workspace root on older PSEC builds. Use the existing
# verified -C implementation for prefix-aware builtins in that worktree.
case "$1" in
  config)
    [[ $2 == --local && ( ( $# == 3 && ( $3 == --list || $3 != -* ) ) ||
                          ( $# == 4 && $3 == --get && $4 != -* ) ) ]] || exec git.exe "$@"
    ;;
  diff)
    for ((i=2; i<=$#; ++i)); do
      case "${!i}" in
        --stat|--shortstat|--name-only|--name-status|--cached|--staged|--check|--no-color) ;;
        --) (( $# - i <= 1 )) || exec git.exe "$@"; break ;;
        *) exec git.exe "$@" ;;
      esac
    done
    ;;
esac
case "$1" in
  status|ls-files|rev-parse|diff|config)
    if [[ -z ${GIT_DIR+x} && -z ${GIT_WORK_TREE+x} && -n $ACHBIT_WORKSPACE_ROOT ]]; then
      here=$(pwd -P) || exit 128
      root=$(cd -P -- "$ACHBIT_WORKSPACE_ROOT" && pwd -P) || exit 128
      if [[ $here == "$root/"* && -d "$root/.git" ]]; then
        # A nested repository or worktree must keep its own discovery.
        dir=$here
        while [[ $dir != "$root" ]]; do
          [[ ! -e "$dir/.git" && ! -L "$dir/.git" ]] || exec git.exe "$@"
          dir=${dir%/*}
        done
        cd -P -- "$root" || exit 128
        exec git.exe -C "$here" "$@"
      fi
    fi
    ;;
esac
exec git.exe "$@"
