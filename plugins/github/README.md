# Achbit GitHub

From this directory run `cargo test --locked` or `cargo build --release --locked`.
Keep `../native-support/{github_plan,protocol,parameters,time}.rs` in the checkout
when building. Package the result using `scripts/package-native.py --plugin github`.
The compatibility provider uses the same planner and projections.

The public URI remains `plugin://github@first-party`. The executable supports
`--version` and one JSON request on stdin via `--call`. In `github.plan.v1` the
plugin proposes a request. The Host recomputes the operation from its approved
input and checks equality before accessing credentials. For search and content
reads the Host supplies bounded data in `github.project.v1`. Authentication,
CI checks, log redaction and mutation receipts remain authoritative in the Host.

The Host resolves the pinned login and GitHub CLI. A missing account file can
use the legacy `ACHBIT_GITHUB_TOKEN` fallback in the Host. Disconnecting a
bound account writes an explicit empty selection. Invalid or expired bindings
also suppress fallback. The independent executable never receives account
paths, tokens, proxy settings or the GitHub CLI. Linux ARM64 requires Bubblewrap
at `/usr/bin/bwrap` with namespace support. If isolation cannot be established,
the call fails before the Host makes a request.

Each write retains its foreground approval. The Host verifies the live login,
repository and any required revision, reconstructs the body from approved
fields, and allows the matching method and target only once. An ambiguous
write needs a remote state check before any further action.
