#!/bin/sh
# The SSH attach protocol owns stdout. Only explicit diagnostics may write to it.
set -eu
fail() { printf 'Achbit CLI: %s\n' "$*" >&2; exit 1; }
launcher=$(readlink -f -- "$0") || fail "Cannot resolve $0."
root=$(dirname "$launcher")
[ "$(uname -m)" = '@MACHINE@' ] || fail 'This package requires Linux @MACHINE@.'
for file in achbit-cli.bin achbit-kernel achbit-host-web achbit-first-party-provider; do
    [ -x "$root/$file" ] || fail "Missing or non-executable $file. Extract the complete archive."
done
for file in session-core/dist/sessionServiceBridge.js node_modules/@achbit/protocol/dist/index.js; do
    [ -r "$root/$file" ] || fail "Missing $file. Extract the complete archive."
done
if [ -z "${ACHBIT_NODE:-}" ]; then
    ACHBIT_NODE=$(command -v node || true)
fi
case "$ACHBIT_NODE" in
    /*) [ -x "$ACHBIT_NODE" ] || fail "Cannot execute ACHBIT_NODE=$ACHBIT_NODE. Set it to the full path of Node.js 20+." ;;
    *) fail 'Node.js 20+ is required. Set ACHBIT_NODE to its absolute path or add node to the non-interactive SSH PATH.' ;;
esac
version=$("$ACHBIT_NODE" --version) || fail "Cannot run $ACHBIT_NODE. Check its system libraries."
major=${version#v}
major=${major%%.*}
case "$major" in ''|*[!0-9]*) fail "Unrecognized Node.js version: $version" ;; esac
[ "$major" -ge 20 ] || fail "Found Node.js $version. Set ACHBIT_NODE to Node.js 20 or newer."
export ACHBIT_NODE
"$ACHBIT_NODE" --input-type=module -e '
    import { pathToFileURL } from "node:url"
    await import(pathToFileURL(process.argv[1]))
' "$root/node_modules/@achbit/protocol/dist/index.js" >/dev/null ||
    fail "Cannot load the protocol with $version. Check the archive and set ACHBIT_NODE to Node.js 20.10+ with JSON import attributes."
libraries=$(LC_ALL=C ldd "$root/achbit-cli.bin" "$root/achbit-kernel" "$root/achbit-host-web" "$root/achbit-first-party-provider" 2>&1) ||
    fail "Install glibc @GLIBC@+, libdbus-1 and libgcc with your system administrator. $libraries"
case "$libraries" in *'not found'*) fail "Missing libraries (glibc @GLIBC@+, libdbus-1 and libgcc required): $libraries" ;; esac
if [ "${1:-}" = --check-env ]; then
    printf 'Linux @MACHINE@, glibc @GLIBC@+ libraries available, Node.js %s (%s)\n' "$version" "$ACHBIT_NODE"
    command -v bwrap >/dev/null || printf 'Optional: Bubblewrap is required for workspace sandbox shell commands.\n'
    printf 'Remote desktop connections require SSH local TCP forwarding to loopback.\n'
    exit 0
fi
exec "$root/achbit-cli.bin" "$@"
