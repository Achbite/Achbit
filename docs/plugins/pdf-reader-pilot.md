# Signed native plugins

The Linux ARM64 desktop preinstalls PDF Reader, arXiv, Documents and GitHub
from the same signed ZIPs used by the marketplace. Each has its own executable
and version. The application carries a read-only copy under `preinstalled/`.
First use needs no plugin download or installation approval. Network,
account and file permissions still apply to the requested operation.

On upgrade the new application supplies the default version. A version
installed separately on this Host takes precedence, even when the application
includes a newer one. An explicit removal suppresses the default. Disabled
entries stay disabled. Existing tool names, session references and access
rules continue to apply. No background installation or account migration is
required.

## Distribution choices

For a standard desktop, provide a [locked export](#signing-and-validation)
of all four plugins. The package also includes four file-backed Skills,
`achbit-frontend-design`, `achbit-backend-design`, `achbit-code-simplification`
and `achbit-skill-creator`. The Documents guide travels with Documents.
PDF Reader and arXiv each carry their own PDF decoder. Updating one leaves
the other unchanged.

For a custom desktop, set any of `ACHBIT_BUNDLED_PDF`,
`ACHBIT_BUNDLED_ARXIV`, `ACHBIT_BUNDLED_DOCUMENTS` or
`ACHBIT_BUNDLED_GITHUB` to `0` throughout the build. A partial selection
still requires a complete locked export. Only selected plugins are staged.

The minimal Linux CLI defaults to the core profile
(`ACHBIT_BUNDLED_PLUGINS=none`). It keeps the CLI, Kernel, SSH Web Host
and Session runtime. Supply Node.js separately. This build omits native
preinstalls and bundled Skills. User extensions and preferences stay in the
user directory. The executing Host determines availability, including over SSH.

| Registration | Session identity | Access after activation |
| --- | --- | --- |
| `native:achbit-pdf` | `plugin://pdf@first-party` | Workspace read |
| `native:achbit-arxiv` | `plugin://arxiv@first-party` | Network read |
| `native:achbit-documents` | `plugin://documents@builtin` | Approved workspace write |
| `native:achbit-github` | `plugin://github@first-party` | GitHub reads and individually authorized writes |

Documents provides the Typst renderer, templates and reference files. The
Host controls output and archiving. The read-only reference
`plugin://achbit-documents@builtin` retrieves verified static content from
the selected release without starting the renderer. Reading this guide
does not activate `document.render` or authorize a write.

Linux runs a verified private copy in the Host's plugin data directory.
A volume mounted with `noexec` prevents both preinstalled and user-installed
programs from starting. Check `runtimeError` in plugin status and consult the
Host administrator. Reinstalling a plugin cannot change this restriction.

The independent GitHub runner currently requires Linux ARM64, Bubblewrap
and working user namespaces. Only the Host can access the selected GitHub
account or perform requests. Plugin installation never authorizes login or
a remote write. An explicit disconnect disables legacy environment fallback.

A Host exposes signed native plugins by registration ID in `plugins` and keeps
the old top-level `pdf` status. `effectiveVersion` reports the selected
version, `bundledVersion` the application copy and `version` the separately
installed copy. The historical `removed` state includes missing plugins.
`removedByUser` distinguishes explicit removal. Check `bundledAvailable`,
`bundledError` and `runtimeError` before offering Restore. An older Host
may omit the newer fields.
A saved plan applies only to its original registration and distribution.
Unqualified local names never identify a signed replacement.

## In-conversation setup

1. Prefer a matching active tool or native model input. Otherwise use
   `plugin.search` with an operation, media type, name or capability.
   The first request can include a suggested query based on an attachment's
   media type or a declared link pattern. Prefer an existing provider.
   Discovery only checks local declarations and available registrations.
   A search by exact URI never substitutes a different plugin.
2. If a matching provider is absent and the executing Host offers
   `details.setup.tool`, invoke that official tool with only its
   `registrationId`. The standard permission card asks once. Do not ask
   a second time, run management commands or open settings on the user's behalf.
3. After approval, `plugin.install` checks the signed official catalog and
   publisher, selects a compatible version, verifies the package and commits
   through the managed operation registry. `plugin.enable` re-enables an
   existing healthy official installation without downloading. Neither tool
   accepts an address, path, version, permission switch or arbitrary command.
4. Session activates the verified URI after the other foreground calls finish.
   Use a newly callable tool directly to continue the original task. An
   extra activation request is unnecessary. Execution permissions
   still apply. On denial, use an already permitted alternative or state the
   limitation without asking again. The decision follows the same task across
   provider continuations. Each registration has its own outcome. Discovery
   and binary file errors respect a previous refusal or failed setup for
   that registration. Enabling changes shared preferences. Search
   again before submitting a second target so its approval is current.
   When an approved change fails, is cancelled or
   has an unknown result, report the original outcome without requesting
   another approval for that target. A new user request can make a fresh choice.
   Respect cancellation.
   Never replace an explicitly removed plugin, repair broken content, roll
   back, change versions or retry a denied operation through this route.
   Login and account consent stay with the user.

The Host offers these actions to the main Agent when its recipe permits both
discovery and activation. The Agent cannot approve the change. The approval
covers the official plugin and operation on the executing Host. The actual
release is resolved after approval. Use the management interface for version
selection or offline ZIPs.

The shared declarations in `userspace/session-core/src/local-agent/pluginCapabilities.json`
map search terms, capability references, attachment media and supported links
to stable URIs. A reader can declare lowercase `fileExtensions` without dots.
A filename in a message without attachments can suggest a discovery query for
reading an existing file. It neither selects a plugin nor grants file access. Host-owned native descriptors bind those URIs to executable
names, permissions, storage and signing contracts. A third-party description
cannot grant an installation route.

New clients request `mediaChoices=1&setupHints=1`. If no reader is available,
`setupMediaTypes` lets the client submit a file reference to discovery.
The model receives the original file only when its existing native file route
is selected. An ambiguous or stale explicit selection still needs a choice.
Old clients and Hosts retain their previous behavior. If setup cannot be
offered, preserve the draft and check the executing Host's configuration.

The independent arXiv reader uses Host-owned rate and cache directories.
It accepts public HTTP(S) endpoints in the Host's HTTPS and all-proxy
variables and honors no-proxy exclusions. Credential-bearing proxy URLs
are rejected to avoid exporting secrets or silently bypassing a proxy.
Configure a supported network route on the executing Host.

## Before changing a distribution

Run the new CLI beside the existing package as the same OS user. On
SSH, run it on the machine that owns the session. Use the same user directories
as the intended installation.

```sh
achbit-cli plugins preflight --previous-dir /path/to/old-package
achbit-cli plugins status native:achbit-pdf
```

The first command is a local, read-only inventory of the old program directory,
settings and registration evidence. Point it at the directory containing
BUILDINFO.json. Missing or incomplete metadata yields an unknown package. The
command does not start a Host, import executables, decide whether to replace
the application or check a live server's ability to service an update.
The second command asks the connected Host for the selected implementation,
platform, current and previous versions, enabled state and most recent operation.
Verify the target before confirming. A running legacy Host may need an orderly
restart after current work is complete.

In **Settings → Plugins**, open the marketplace to find a plugin by name,
type or topic. Review the selected version and download size. A disabled reader remains disabled
across installation, repair, update, rollback and restoration. If the model
accepts PDF input itself, the original document can still be submitted through
that existing route. If the Host cannot offer in-conversation setup, resolve missing or
ambiguous readers before returning to the preserved draft.

## Install and maintain

```sh
achbit-cli plugins search arxiv
achbit-cli plugins install --market achbit-arxiv --plan
achbit-cli plugins search pdf
achbit-cli plugins install --market achbit-pdf --version 1.0.0 --plan
achbit-cli plugins apply <planId> --request-id <uniqueId>
achbit-cli plugins update native:achbit-pdf --market --version 1.0.1 --plan
achbit-cli plugins rollback native:achbit-pdf --plan
achbit-cli plugins repair native:achbit-pdf --plan
achbit-cli plugins disable native:achbit-pdf --plan
achbit-cli plugins enable native:achbit-pdf --plan
achbit-cli plugins remove native:achbit-pdf --plan
achbit-cli plugins restore native:achbit-pdf --plan
```

These commands are alternatives. Use `install` for a missing plugin and
`update` for a newer version of a preinstalled or separately installed plugin.
Each line ending with `--plan` creates a separate preview. Inspect the returned
JSON and confirm that specific plan with `apply`. Version numbers above are
isolated test examples. The plan expires after 15 minutes and becomes invalid
when its target, registration or enabled state changes. The Host keeps up to
64 previews and 128 operation records. Reuse a request ID only to query the
same submission. Never retry an unknown outcome as a new installation without
checking the current state. Interactive terminals may omit `--plan` and answer
the confirmation prompt. For noninteractive work, use explicit preview and
confirmation.

```sh
achbit-cli plugins apply <planId> --request-id <uniqueId> --async
achbit-cli plugins operation <operationId>
achbit-cli plugins cancel <operationId>
```

A queued operation can continue after the client disconnects. Only a terminal
successful receipt confirms completion. Cancellation before commit prevents a
switch. During commit, query the final result. If the Host stops unexpectedly,
check the current selection before starting a new operation.

| Goal | Operation |
| --- | --- |
| Undo the first update from the application copy | **Restore preinstalled version** revalidates the application copy and discards the separately installed version and its rollback copy. No download is needed. |
| Switch between two separately installed versions | **Roll back** exchanges the current and previous verified copies when `previousVersion` exists. |
| Repair a damaged version | **Repair** requires the identical signed ZIP. If the application receipt itself is unreadable, repair the application. |
| Hide a preinstalled plugin | **Disable** keeps the plugin available for later re-enablement. |
| Remove a separately installed plugin | **Remove** also suppresses the application copy on this Host. Use **Restore preinstalled version** to select it again. |

The Host retains one rollback version and protects files still bound to
prepared calls. Cleanup resumes after an interruption. A damaged or revoked
selection never silently falls back to the application copy. Disabling,
removing, restoring or repairing a plugin invalidates unstarted bindings.
After recovery, submit a new request.

### Offline and remote use

```sh
achbit-cli plugins install native:achbit-arxiv --offline /path/to/signed-arxiv.zip --plan
achbit-cli plugins install --offline /path/to/signed-reader.zip --plan
achbit-cli plugins update native:achbit-pdf --offline /path/to/newer-reader.zip --plan
achbit-cli plugins repair native:achbit-pdf --offline /path/to/original-reader.zip --plan
```

Transfer the archive to the **executing Host** first. This path does not upload
files through the management API. Use an absolute path on that machine. An
offline installation requires the same trusted publisher, ABI, platform and
file checks. Revocation checks use the signed history available on that Host,
including the desktop snapshot and later verified catalogs. The offline ZIP
must still be valid for installation.

## Compatibility limits

- The legacy inventory continues to list ordinary registrations. For an
  ordinary CLI named pdf, use its exact registration ID or installed path.
  The native registration has the reserved management ID `native:achbit-pdf`.
  Its existing session URI remains `plugin://pdf@first-party`.
- Ordinary marketplace receipts describe a particular local registration and
  content. A local update can drop that receipt. Matching names do not prove
  marketplace origin or publisher trust.
- A legacy window can add disabled entries. Re-enabling requires a current
  client that supplies the previous list. A legacy **daemon** cannot enforce
  native removal or revocation. Restore or disable the reader before switching
  back to a legacy daemon. Do not run old and new daemons against a shared
  configuration at the same time.
- For an application rollback, keep the previous program and a complete
  pre-upgrade snapshot of the user root. Stop both Hosts and preserve a
  separate copy of newer data. Restore in place, preserving the identity
  of registered private work directories. Recreating a directory at the
  same path can trigger `storage_private_root_changed`. The old snapshot
  lacks later messages and plugin decisions. If the registry format is
  unknown, use a compatible Host. Do not delete the registry to recover.
- Before upgrading from 0.8.11, finish or stop pending requests. If a tool
  was cancelled during shutdown but its run is still active, confirm the
  affected session and run with `achbit-cli show --session <session-id>`. To stop that run, use
  `achbit-cli cancel --session <session-id> <run-id>`. Check that it
  settled before sending the next message. A cancelled or failed run can
  return a nonzero status. A pending approval from a prior Host cannot
  authorize an operation on the new Host.

## Signing and validation

A production Host requires two different build-time public keys,
`ACHBIT_MARKET_PUBLIC_KEY` and `ACHBIT_NATIVE_PUBLIC_KEY`. Existing builds can
use `ACHBIT_PDF_PUBLIC_KEY` as the publisher-key fallback. Without two keys the
public pilot is unavailable. Debug builds support an isolated loopback
marketplace with an absolute `ACHBIT_USER_ROOT`. Never distribute test keys.
The marketplace repository documents test signing and index generation in
`native/README.md`.

Each plugin has its own Cargo workspace. Run `cargo test --locked` and
`cargo build --release --locked` in `plugins/pdf-reader`, `plugins/arxiv`,
`plugins/documents` and `plugins/github`. Documents also needs the source
tree for `skills/achbit-documents`. Keep the shared sources in
`plugins/native-support`. Packaging requires OpenSSL 3 and readelf on Linux.

In the marketplace checkout, follow **Prepare a locked desktop baseline**
in `native/README.md`. Review the output of `scripts/check_v2.py`, then
pass the reviewed file to `scripts/assemble_offline.py --lock` with the
same target, previous index, signed catalog, archives and trusted keys.
The output must contain all four releases. An inventory of loose ZIPs alone
cannot establish the desktop baseline.

In the product checkout, set the two public keys above and point
`ACHBIT_PREINSTALL_DIR` at the locked export visible inside the build
container. Pin the receipt before compiling the Host.

```sh
ACHBIT_PREINSTALL_SHA256="$(python3 scripts/preinstall.py --digest)" || exit 1
export ACHBIT_PREINSTALL_SHA256
bash ./build.sh --stage runtime-linux
```

The packager verifies the export again and compares the receipt against
the compiled Host. A change requires a fresh review and rebuild. For local
Linux ARM64 development, run `bash scripts/build-dev-host.sh -p achbit-cli -p achbit-host-web`
in the project container. The GUI development scripts and CLI integration
tests use the same helper. Without signing configuration, it creates isolated
inputs with `scripts/dev-preinstall.py` and stages the plugins beside the
debug Host. Daily runtime and Debug builds share that preparation and embed
the verified baseline in the application.
Use a separate `CARGO_TARGET_DIR` if the target already contains
an unmanaged preinstall directory. Keep those builds isolated from real
profiles and public releases.

Run `python3 scripts/tests/preinstall.py` and `python3 scripts/tests/build-platforms.py`.
In an isolated user directory, check first use without an index server,
an upgrade from an older Host, an explicit update, restoration without a
download, a second update with rollback, tampering and withdrawal. Check that
disabled entries and removals survive application replacement.

### Historical pilot checks

These suites target the older debug builds that allowed installation over
an unversioned bundled reader. Use matching historical binaries and sources
when reproducing that baseline.

```sh
python3 scripts/tests/native-pilot.py \
  --cli /path/to/debug/achbit-cli --market-repo /path/to/achbit-plugins \
  --agent-cli /path/to/debug-without-readers/achbit-cli \
  --pdf-v1 /path/to/pdf-1.0.0 --pdf-v2 /path/to/pdf-1.0.1 \
  --arxiv-v1 /path/to/arxiv-1.0.0 --arxiv-v2 /path/to/arxiv-1.0.1
python3 scripts/tests/pdf-reader-pilot.py \
  --cli /path/to/debug/achbit-cli --market-repo /path/to/achbit-plugins \
  --v1 /path/to/reader-1.0.0 --v2 /path/to/reader-1.0.1
```

The test creates separate ephemeral keys, a private user root and a loopback
catalog. It exercises release selection, tampering, cancellation, replay,
restart, offline import, withdrawal and explicit recovery. It never publishes
a release or writes to the user's normal plugin directory.
