# Signed native plugins

The compatibility build includes PDF Reader, arXiv, Documents and GitHub. An upgrade alone never
fetches, enables or replaces a plugin. Existing URI selections, disabled
preferences, file access and tool names survive the change. Desktop Skill
selection is unchanged.

## Distribution choices

Set the following switches for the **whole build**, never at runtime.
The normal packaging scripts configure the provider features accordingly.
For the Linux CLI use `ACHBIT_BUNDLED_PLUGINS=none` to omit the shared
provider, preinstalled native tools and bundled Skills. The archive keeps
the CLI, Kernel, SSH Web Host and Session runtime. Node.js remains a system
dependency. User extensions and their settings stay in the user directory.
The compatibility desktop keeps its existing preinstalled tools and Skills.
Changing the CLI profile alone does not migrate desktop users.

Individual compatibility builds can set `ACHBIT_BUNDLED_DOCUMENTS=0` and
`ACHBIT_BUNDLED_GITHUB=0` independently. The table below describes the
two reader switches with the other defaults unchanged.

| ACHBIT_BUNDLED_PDF | ACHBIT_BUNDLED_ARXIV | Bundled readers | PDF text decoder in provider |
| --- | --- | --- | --- |
| 1 | 1 | PDF Reader and arXiv | Yes |
| 0 | 1 | arXiv | Yes, for full-text fallback |
| 1 | 0 | PDF Reader | Yes |
| 0 | 0 | Neither | No |

For manual builds, source `scripts/build-readers.sh` and call
`achbit_build_host cargo build --release -p achbit-kernel-daemon -p achbit-first-party-tools -p achbit-host-web -p achbit-cli`.
This pairs the distribution policy with the provider features.
Removing both readers leaves document rendering, GitHub and the rest of
the provider in place. Each independent binary includes its own decoder so
either can be installed, updated, disabled or removed without the other.

| Registration | Session identity | Access after activation |
| --- | --- | --- |
| `native:achbit-pdf` | `plugin://pdf@first-party` | Workspace read |
| `native:achbit-arxiv` | `plugin://arxiv@first-party` | Network read |
| `native:achbit-documents` | `plugin://documents@builtin` | Approved workspace write |
| `native:achbit-github` | `plugin://github@first-party` | GitHub reads and individually authorized writes |

Documents provides the Typst renderer, templates and reference files. The
Host controls output and archiving. Selecting the independent version binds
its guide to the same executable for the lifetime of the request. Restricting
external execution also blocks launching its guide reader or PDF renderer.

The independent GitHub runner currently requires Linux ARM64, Bubblewrap
and working user namespaces. Only the Host can access the selected GitHub
account or perform requests. Plugin installation never authorizes login or
a remote write. An explicit disconnect disables legacy environment fallback.

A Host exposes signed native plugins by registration ID in `plugins` and keeps
the old top-level `pdf` status. An absent reader retains the historical
`removed` state. Use `bundledAvailable` to determine whether Restore exists.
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
to stable URIs. Host-owned native descriptors bind those URIs to executable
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
Use the bundled build for environments that require embedded proxy credentials.

## Before changing a distribution

Run the compatibility CLI beside the existing package as the same OS user. On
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

In Settings, open Plugins to manage the reader or visit the plugin marketplace.
Review the version, target and download size. A disabled reader remains disabled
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

An update must be newer. Rollback exchanges the active and retained versions
after revalidation. Repair requires the exact signed ZIP of the active version.
Removal suppresses both the independent and bundled reader on this Host.
Restore explicitly returns to the bundled reader and drops the independent
registration. The Host keeps one rollback version and protects files still bound to
prepared calls. It reclaims retired instances after the last binding is released.
Startup retries interrupted cleanup. A damaged or revoked copy never silently
selects the built-in reader. Disabling, removing, restoring or repairing a
reader invalidates outstanding unstarted bindings. Re-enable or reinstall it
and submit a new request.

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
file checks. It only knows revocations in the last verified catalog available
to that Host. The offline ZIP must still be valid for installation.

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
- This compatibility release does not implement a new default distribution or
  unattended plugin migration. Keep the existing program and a backup of the
  full user root for a planned application rollback. If the registry format
  is unknown, use a compatible Host. Do not delete the registry to recover.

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
tree for `skills/achbit-documents`. The marketplace can validate a complete
index with `scripts/check_v2.py` and stage verified ZIPs with
`scripts/assemble_offline.py`. Use the Host's offline installer for each ZIP.
The inventory alone confers no authority to install or activate code.
Keep the shared sources in `plugins/native-support`. To check a pair of
test builds, run this command in the product checkout with a packaged debug CLI,
the adjacent marketplace checkout, OpenSSL 3 and a compatible target. On Linux
the packager also uses readelf.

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
