# Achbit arXiv

Build from this directory using its own lockfile. Keep the two shared Rust
sources in the checkout, `../native-support/http.rs` and
`../native-support/pdf_pages.rs`. The executable does not load Achbit, the
compatibility provider, Typst or the workspace PDF Reader at runtime.

```sh
cargo test --locked
cargo build --release --locked
```

`achbit-arxiv --version` reports the independently versioned executable.
`achbit-arxiv --call` accepts one JSON request of up to 4 MiB on stdin and
returns one JSON result on stdout. Tool errors are JSON results. Invalid
transport exits unsuccessfully. The logical tool names remain
`arxiv.search` and `arxiv.read` under `plugin://arxiv@first-party`.

```json
{
  "name": "read",
  "arguments": {"id": "1706.03762v7", "view": "fullText"},
  "context": {"achbit": {
    "arxivRateDirectory": "/private/test/rate",
    "arxivPaperCache": "/private/test/papers"
  }}
}
```

Only the Host supplies these paths. The call uses the existing network-read
permission. Atom requests share a per-user rate limiter. The caller owns the
temporary paper cache and must create it before passing the path. Full text
uses versioned HTML with a fallback to the published PDF text layer. It
does not accept a local PDF path or an arbitrary download URL.

Keep a separate temporary cache for each reader generation. The first read
at offset zero refreshes old HTML. A transient network failure can return
the previous text with a `cacheWarning`. Old PDF text remains usable.
Pagination offsets refer to rendered UTF-8 bytes. Pass the entire `next`
object to continue. Older HTML adds `htmlRevision` to `next`, including
at section boundaries. If another reader refreshes the cache or the old
copy expires, `arxiv_cursor_stale` tells the caller to restart the
section at offset zero without `htmlRevision`. Older clients can still
submit a bare offset. It cannot identify the previous rendering, so
restart the section after an upgrade or cache refresh.

For release packaging use `scripts/package-native.py --plugin arxiv` from
the product root. The default compatibility provider includes this same
source. For a distribution without either reader, build the provider without
default features, and build all binaries with both `ACHBIT_BUNDLED_ARXIV=0`
and `ACHBIT_BUNDLED_PDF=0`. A distribution retaining one reader must enable
its provider feature (`bundled-arxiv` or `bundled-pdf`) and corresponding Host
setting together. Keeping arXiv requires the shared PDF decoder.
