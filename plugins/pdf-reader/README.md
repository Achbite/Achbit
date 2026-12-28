# Achbit PDF Reader

Keep the shared page decoder at `../native-support/pdf_pages.rs` when building from this checkout. The executable needs no other plugin at runtime.

Build and test this directory as its own Rust workspace. The crate has its own
version and lockfile.

```sh
cargo test --locked
cargo build --release --locked
```

The binary is `achbit-plugin-pdf` (`.exe` on Windows). `--version` prints the
package name and version. `--call` accepts one JSON request on stdin (at most
4 MiB) and writes one JSON result to stdout.

```json
{
  "name": "read",
  "arguments": {"path": "paper.pdf", "startPage": 1, "endPage": 3},
  "context": {"achbit": {"workspaceId": "example", "resolvedWorkspaceTargets": ["/work/paper.pdf"]}}
}
```

Achbit authorizes the workspace read and supplies one resolved path. The reader
opens that path and echoes the logical path in the result. The process trusts
its caller to supply an authorized target. Running it directly uses the invoking
account's file access. Tool errors use the existing JSON error object. Invalid
transport input exits unsuccessfully and writes a diagnostic to stderr.

The returned `startPage` and `endPage` describe the pages processed. When the
128 KiB text limit cuts off a page, `truncatedOutput` is true and
`firstIncompletePage` identifies the first page whose text was not fully
delivered. Request a smaller range starting at that page. If a single page
already exceeds the limit, report the missing text instead of retrying the
same page. Older readers may return only the truncation flag.

The Host owns the `plugin://pdf@first-party` identity, `pdf.read` tool schema
and workspace permission. The marketplace and the desktop preinstall use the
same signed plugin archive. Distribution uses the repository's
`scripts/package-pdf-reader.py` outside this crate. The build itself does not
access market credentials or publish a release.
