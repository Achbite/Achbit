# Achbit Documents

Build from this directory with `cargo build --release --locked` and test with
`cargo test --locked`. Keep `../../skills/achbit-documents/` and
`../native-support/document_guide.rs` in the checkout at build time. The executable embeds these files and the Typst renderer.
Package with `scripts/package-native.py --plugin documents` from the root.

Existing sessions keep `plugin://documents@builtin` and `document.render`.
The Host binds the approved output path, checks the selection, writes the
file atomically and archives the resulting version. HTML and Markdown already
contain the final bytes and need no compiler. A PDF request sends only
self-contained UTF-8 source on stdin to `achbit-documents --render-pdf` and
takes PDF bytes from stdout. The limits are 1 MiB of source and 32 MiB of
output. A syntax error, cancellation or unavailable renderer leaves the
previous file intact.

The Host reads embedded guidance through `--read-skill`. It accepts only
the named Documents references, license notices and templates in a `skill.read` request,
never an arbitrary filesystem path. The executable also supports `--version`.
