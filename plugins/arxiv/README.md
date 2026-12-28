# Achbit arXiv

Build from this directory using its own lockfile. Keep the shared Rust sources
`http.rs`, `protocol.rs`, `parameters.rs`, `time.rs` and `pdf_pages.rs` in `../native-support/`. The executable includes its own PDF decoder and runs independently of the
workspace PDF Reader.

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

The first HTML excerpt includes a `sections` directory. Its optional `tables`
arrays give numeric hints for captions such as `Table 4:` immediately above
or below a rendered grid. The directory includes up to 32 hints per paper.
Select the entry's `section` to read the actual rows. Verify the caption and
column headers in the returned text. Unnumbered tables, older renderings and
other caption formats can lack hints. The directory leaves the original text
and continuation offsets unchanged.

For release packaging use `scripts/package-native.py --plugin arxiv` from
the product root. The marketplace and the desktop preinstall use the same
signed plugin archive. Set `ACHBIT_BUNDLED_ARXIV=0` to omit the preinstall.
