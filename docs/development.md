# Development and validation

Use the Docker development environment for dependencies, shared TypeScript, GUI resources, tests, and general builds. The macOS packaging stage delegates native compilation and signing to the Mac host. Start with the [build instructions](../README.md#build-from-source).

## Development container

On the host, run `make shell` from the checkout you intend to build. It checks the host, updates the development image, creates or reuses the configured container and opens a shell in `/workspace`. That directory is your checkout. Build outputs in `bin/` are visible on the host. On macOS the command also starts the native build bridge. Set up signing before your first native macOS build.

### Startup troubleshooting

- Run `make docker-info` to see the selected checkout, container, ports and cache volumes even when Docker is offline.
- Run `make docker-check` to repeat the automatic startup checks without building an image or starting a container. Check `docker buildx version` and `docker info` in the same terminal if Docker is unavailable. The selected engine must run Linux containers. On macOS, check `python3 --version` as well.
- If port 31246 is busy, choose a free one with `make shell ACHBIT_HOST_PORT=31346`. The port check uses Python 3 or `nc` when available. Docker checks the final binding when it starts the container.
- The first build needs network access. If Docker cannot fetch `docker/dockerfile` or the Rust base image, check the engine's DNS, proxy and registry mirror settings. For later package download failures, set the relevant overrides in the ignored `.achbit-worktree.mk` and rerun `make shell`. APT uses `ACHBIT_APT_MIRROR` and `ACHBIT_APT_SECURITY_MIRROR`, Node.js and npm use `ACHBIT_NODE_DIST_BASE` and `ACHBIT_NPM_REGISTRY`, and rustup uses `ACHBIT_RUSTUP_DIST_SERVER` and `ACHBIT_RUSTUP_UPDATE_ROOT`.

Docker rebuilds affected layers when image inputs or build arguments change. BuildKit retains APT downloads across rebuilds. Editing application source alone reuses the existing image layers. A failed build stops before opening the shell.

### Multiple checkouts and caches

Each checkout needs a distinct container name and a free host port. To keep another checkout's container running, use the following command in the second checkout.

```bash
make shell CONTAINER_NAME=achbit-my-task CONTAINER_HOSTNAME=achbit-my-task ACHBIT_HOST_PORT=31346
```

Reuse the same settings for other host commands. To save them, copy [the example](../.achbit-worktree.mk.example) to `.achbit-worktree.mk` in the second checkout and adjust the name and port.

New containers share the pnpm store and Cargo registry. The default `target` and `node_modules` volume names use a checksum of the physical checkout path, so two directories named `Achbit` can have separate build caches. Existing volumes stay on disk. To keep using the old `achbit-Achbit-cargo-target` and `achbit-Achbit-node-modules` volumes, set `ACHBIT_CACHE_SCOPE := Achbit` in `.achbit-worktree.mk` before creating the container. Substitute the previous scope for your checkout.

### Routine cache maintenance

Between builds and tests, run `bash scripts/clean-caches.sh --maintenance` inside the selected project development container to preview cleanup, then add `--yes` to execute it. This removes disposable Vite, test, npm download and APT archive caches and old Kernel test scratch directories. Cargo targets (including incremental and sccache), installed dependencies, shared dependency stores, packaged products and task receipts remain available. The ordinary build lock serializes execution with packaging. Run the command as needed.

## Version updates and delivery

The product version is owned by `Cargo.toml` under `[workspace.package].version`. Required package manifests are synchronized mirrors. Use the version command inside the development container:

```bash
python3 scripts/version.py show             # Read the canonical version
python3 scripts/version.py set <next-version>
python3 scripts/version.py sync             # After editing the canonical field directly
python3 scripts/version.py check            # Read-only consistency check
```

Replace `<next-version>` with the intended semantic version, without a `v` prefix. `set` changes the canonical field and synchronizes the mirrors; `sync` uses the value already in that field. These are alternative update paths. Repeating either with an already synchronized version leaves files unchanged. `show` and `check` also work on the host.

`scripts/version.py` owns the mirror list: package JSON versions, the separate GUI Cargo manifest, Tauri configuration, citation metadata, and local Achbit packages in the GUI Cargo lockfile. It uses `cargo update --workspace --offline` to refresh that lockfile while retaining unrelated locked dependencies. The root Cargo lockfile is generated and ignored. Dependency constraints, protocol versions and historical release text retain their own versions. If Cargo fails, its error remains visible and the metadata changes remain available for review; resolve the reported cause and run `sync` again.

Build and package producers read the canonical version. `package-updates.py manifest` also defaults to it; an explicit `--version` remains available when preparing a feed for an isolated Debug build or an existing release. `ACHBIT_BUILD_VERSION` applies only to isolated Debug builds and leaves source metadata unchanged.

A version edit changes source metadata; Git operations, builds and publication remain separate authorized actions. Existing tags and published releases retain their historical identity. The Git tag and GitHub Release title both use the exact project version, such as `0.7.90`. The publisher derives both from the version and checks both after upload and publication. Record engineering evidence in the development receipt.

### Bilingual releases

Publish one set of artifacts for each selected platform and architecture. The same installer, portable archive and updater serve both languages.

- **GitHub Release page.** Use the headings `## English` and `## 简体中文` in the UTF-8 Markdown body. In each section, give the same user-visible changes, identify the relevant downloads, and explain any necessary upgrade or migration steps. Keep asset names, commands, paths and version numbers identical in both sections.
- **Bundled guide.** Maintain both languages in [Installation and everyday use](distribution.md). Cover installation, first use, resuming a conversation, updates and user files in each language. The normal portable archive exposes this guide as `README.md`. The installed runtime also carries `docs/distribution.md` in its resources. Agent, debugging and plugin technical references are maintained in English.
- **Draft review.** The release maintainer compares the two sections, checks the download names against the draft assets, and opens the bundled guide from each selected platform's staged package. Confirm both language links work offline before publishing.

### Daily source saves and pushes

Release means publishing product artifacts, not an ordinary code save. A request to commit, push or change the version does not implicitly request tests, compilation, a PR, merge, tag or Release.

For daily saves, use normal Git operations on the authorized development branch. Review all intended changes, group complete source changes by responsibility, stage explicit paths or reviewed hunks, inspect the staged diff, and follow the [commit message convention](../CONTRIBUTING.md#commit-messages). Keep packages, logs, credentials and task-local inputs out of source commits. Synchronize a requested version with `scripts/version.py` in the development container and review its owned mirrors; a separate version commit keeps source changes reviewable.

Push only with explicit authorization, to the verified remote and branch, without force. Preserve existing work and hooks. Remote divergence requires an integration decision rather than an automatic rebase or merge. Report the commit/push range, final status and version separately from package or publication results.

If the user explicitly excludes tests or builds for a source save, honor that scope. Git scope checks and version consistency do not imply a test/build suite. Do not change test profiles or assertions, and do not present unexecuted validation as passed. Existing development validation and its failures retain their own evidence; a source save alone does not repeat them or rebuild a running installation.

### Automated submission and release

For an explicitly requested validated automation or artifact-publication workflow, use the host entrypoint `bash scripts/release.sh`. The agent fills in UTF-8 JSON text; `scripts/release.py` owns staging, grouped commits, version synchronization, tests, compilation and the selected remote operations within that activation. Do not manually duplicate those activated stages. This entrypoint is optional for daily source saves, and its `local` mode is not a no-test, no-build commit route.

| `mode` | Effects after `--confirm` |
| --- | --- |
| `local` | Grouped local commits, optional version commit, `test.sh required`, `build.sh --stage code`; no remote access |
| `pr` | Local flow, push to `origin`, create a PR or verify and reuse a matching open PR; no merge |
| `merge` | PR flow, merge commit, fast-forward the selected local source branch; no tag or Release |
| `release` | Merge flow, package explicit platforms from the merged commit, sign/feed, tag, draft/upload, publish and verify |

Prepare the development container with the existing `make shell` entrypoint. The script reads `container` and `workdir` from `make docker-info` (including `.achbit-worktree.mk`), then verifies the running container's exact source mount. Tests and general builds run inside that container with the installed Cargo/pnpm PATH; macOS packaging uses its existing host bridge. Remote modes require an authenticated `gh` and access to `origin`. The script does not install dependencies on the host, start replacement containers or restart applications.

A minimal local input is:

```json
{
  "mode": "local",
  "branch": "fix/my-change",
  "commits": [
    {
      "message": "docs: clarify the development workflow",
      "paths": ["docs/development.md"]
    }
  ]
}
```

`branch` must be the current non-protected branch. Each `paths` item is an exact repository-relative file, not a directory, glob or hunk. Groups must cover all current non-ignored changes exactly once; an existing staged index or unlisted change is rejected rather than silently included. Renames are represented by old and new paths. Use `"commits": []` for already committed, clean source. Optional `version` and `version_message` delegate synchronization to `version.py` and produce a separate version commit only if its owned files change.

For `pr`, `merge` or `release`, supply `base` and the English PR title and body. The CLI uses the supplied text to create a new PR. For an existing PR it reads the live title and body; it never replaces them with the manifest. Use the [PR template](../.github/pull_request_template.md) and [reporting guide](contributing/agent-report.md). The script checks for content under all three required headings before printing the plan or carrying out any action. It accepts level-two or level-three headings. A specific account of a skipped check and the remaining gap is valid verification information.

If the existing title or body differs, the command stops before merging and writes `PR-text.diff` (live text → manifest) in its local output directory. The source branch may already have been pushed. Review the diff privately. If the live text is right, copy it to the manifest; if a passage needs an update, reconcile it with the author or maintainer, edit just that passage on GitHub, and align the manifest with the newly read text. Do not drop qualifications or media to make the comparison pass. A merge activation rechecks the text immediately before its request; `--match-head-commit` pins the source commit, not the description. Follow the interrupted-run procedure below rather than replaying remote effects blindly.

For example, a documentation PR with a pending check can use this fragment.

```json
{
  "base": "main",
  "pr": {
    "title": "Document how to resume a TUI conversation",
    "body": "### Problem and impact\nTUI users need to find an existing conversation.\n\n### Reproduction or change\nAdd a /sessions example to the bundled guide.\n\n### Verification and results\nDocumentation draft only. The example still needs to be checked in a packaged TUI."
  }
}
```

Merge the fragment into the same input object and replace the example with your own change and verification results. `release` mode additionally requires:

```json
{
  "release": {
    "notes": "## English\n\nThe bundled guide now explains how to resume a conversation. Choose the macOS .pkg, Windows Setup .exe, or Linux .AppImage for your architecture.\n\n## 简体中文\n\n随包指南已补充继续已有会话的步骤。请按平台和架构选择 macOS 的 .pkg、Windows 的 Setup .exe 或 Linux 的 .AppImage。",
    "platforms": ["macos", "windows", "linux"],
    "prerelease": false
  }
}
```

Use actual changes and download names for the requested platforms. Each selected platform must build successfully. Release mode checks both language headings for body text before any Git or GitHub operation. The maintainer checks that the translations describe the same changes and instructions. PR and Release text are passed as actual UTF-8 files to `gh`, then read back and compared. Do not describe the workflow's future checks as already passed. The supplied PR title/body also provide the merge commit text. Public notes exclude test counts, TCRs and build receipts.

```bash
# Read-only plan: no version writes, commits, container work or remote requests.
bash scripts/release.sh --input .task-artifacts/submission.json

# Execute only the scope authorized in that input.
bash scripts/release.sh --input .task-artifacts/submission.json --confirm
# Optional: --output .task-artifacts/my-submission (must not already exist)
```

`--confirm` activates local effects too; it does not grant authority beyond the user's request. There are no `--skip-tests`, `--from` or `--resume` flags. One activation owns one `required` run and one code build; do not duplicate them manually. Reuse separately completed package acceptance without expanding it into a new full suite, real-model conversation or all-platform acceptance matrix. For ordinary source saves that exclude validation/builds, use the daily Git route above instead of activating this workflow. If the user explicitly requests this automated workflow while forbidding one of its mandatory stages, explain that capability conflict rather than inventing a skip flag or interrupting the run to simulate one.

The program uses merge commits, never force-pushes or bypasses repository checks. The remote base must already be an ancestor of the source. The pushed head is pinned for merging; if GitHub queues the merge rather than completing it, the workflow stops before packaging/tagging. If the actual merge tree differs from the validated source tree, it also stops. Packages are built after the merge from that exact merge commit, not relabeled pre-merge binaries. Only the selected local source branch is advanced; unrelated local branches/worktrees are untouched.

By default, source branches are retained. If repository policy deletes the remote source branch on merge, the program requires explicit authorization via `"allow_remote_branch_deletion": true`; it never deletes the local source branch. Temporary test-branch cleanup is a separate, explicitly authorized action.

Each activation writes `input.json`, per-stage logs and `receipt.json` under a new `.task-artifacts/submission-<timestamp>/` directory. Release output is isolated in its `bin/`, not the running application's `bin/`. A failure preserves local commits, remote effects and the original exit status; it does not roll back or blindly replay. An existing output directory is rejected. Inspect the receipt and resolve the failed operation before defining another authorized invocation; this initial entrypoint does not resume partial remote releases. Interrupts stop owned host/container processes; an unconfirmed container cleanup retains its PID evidence and release lock for diagnosis.

In `receipt.json`, `pluginBuild` records the initial build settings (`scope: input`). Check `packagePlugins` by archive name for the native plugin URIs, bundled Skill flag, public key fingerprints and optional preinstall digest read from each desktop or minimal CLI archive's `BUILDINFO.json`. A single release can ship a preinstalled desktop and two minimal CLIs. Verify installers and updater packages separately.

Publication first uploads the complete requested asset set to a draft, compares names/sizes and stored notes, then publishes and downloads the feed for comparison. Stable releases are checked against the remote latest-release record; prereleases are not marked latest. A passed fixture test or successful build does not establish live GitHub delivery, signing, native GUI startup or real-provider acceptance. Report those evidence levels separately. Preserve existing installations, auto-update preferences and unrelated sessions; cache cleanup is not a release requirement.

## Build and update

Daily builds (`make build`, `bash ./build.sh`, Debug and the development Host)
build independent plugins with temporary signing keys when no distribution
inputs are configured. Linux ARM64 includes PDF Reader, arXiv, Documents and
GitHub. Other local targets omit GitHub with a build notice because its
sandbox requires Linux ARM64. Explicitly requiring it on an unsupported Host
fails. Local keys authenticate only that build's plugins. Use an isolated
profile when testing to keep user-installed versions and preferences separate.

For a [signed desktop distribution](plugins/pdf-reader-pilot.md#signing-and-validation),
supply both trusted public keys and a locked marketplace export visible to
the builder. The Host and final package must use the same receipt. Signed
desktop preinstalls for distribution currently require Linux ARM64. An
incomplete or invalid configuration fails the build. A regular `package`
stage never creates temporary signing inputs.

Inside the container:

```bash
# Compile and update the local runnable product:
bash ./build.sh
# Build all available desktop packages (the minimal Linux Host has its own stage):
bash ./build.sh --stage package
# Or select a single package:
bash ./build.sh --stage package-macos
# Or: --stage package-windows / --stage package-linux
```

The default `runtime` stage compiles shared TypeScript and GUI resources, compiles native programs for the development host, and replaces its complete runnable product in `bin/`. On macOS it uses the native host bridge to compile and sign `bin/macos-arm64/Achbit.app` and the Computer Use helper. Windows/WSL updates `bin/win64`; Linux updates `bin/linux-arm64` or `bin/linux-x64`. The Docker entrypoint uses `ACHBIT_BUILD_HOST_OS`, supplied by `make shell`, to select the host rather than treating every container as a Linux desktop. An unavailable selected host fails explicitly. `runtime-macos`, `runtime-windows`, and `runtime-linux` select a runtime directly.

Daily builds include the current Kernel, Host, CLI/TUI, Session, GUI, runtime dependencies and product resources. They retain the existing release profile, compiler caches and user data, and generate no ZIP, tar.gz, PKG or Setup. Existing distribution archives remain from the last explicit package build. `make build` and `pnpm build` select this same path; `make package` and `pnpm package` select explicit full packaging.

On Windows, an open GUI, Kernel or bundled Node can lock its image. The build checks existing program images before compiling and again before publishing; it never stops applications. To update the same `bin/win64`, close programs using that runtime and rerun the build. If nothing is running, check the reported file's write permissions. To keep the active runtime untouched and still produce a **normal** build, choose a fresh output directory inside the checkout (not inside the active runtime):

```bash
ACHBIT_OUTPUT_DIR=.task-artifacts/windows-next bash ./build.sh --stage runtime-windows
# Runnable product: .task-artifacts/windows-next/win64/ (bin/win64 is not updated.)
```

Debug builds keep their fixed `bin/debug` root. `--stage code` alone is not a Windows runtime build.

After building on macOS, open `bin/macos-arm64/Achbit.app` from this checkout. A copy installed in `~/Applications` is a separate product. To switch a running local Host to this build, finish active work and save drafts and settings. Use **Settings → About → Quit Achbit** to stop the shared Host and disconnect its clients, then reopen the checkout's app. Closing the window alone keeps the previous Host running.

For compiler outputs alone, use `bash ./build.sh --stage code`. It compiles shared TypeScript, GUI resources, the Linux Rust workspace and native GUI shell in Docker, without updating `bin/`. Outputs remain in `userspace/*/dist`, `userspace/gui/dist-achbit-gui`, and the container's `CARGO_TARGET_DIR/release` (normally `/workspace/target/release`, backed by a Docker volume).

Package stages compile the selected targets before assembling runtime directories and distribution files. Unavailable targets are reported explicitly and a failed build returns an error. Windows builds run in the Docker toolchain. Linux desktop packages match the container's architecture. Native macOS packaging needs an Apple Silicon Mac and the host requirements described in the README.

For macOS local development, including forks, run `bash scripts/setup-macos-signing.sh` once on the Mac before packaging. It prepares a persistent signing identity in your login Keychain. It does not require an Apple Developer account or put the private key in the repository or package. An existing identity can be selected with `ACHBIT_MACOS_SIGN_IDENTITY`. For a dedicated development keychain, configure the Mac-host signing profile described in [macOS signing](product/operations.md#macos-signing); setup then validates that profile, and subsequent native signing unlocks and explicitly selects its keychain.

Daily runtime builds reuse that identity and the existing application identifiers. They sign updated contents automatically and refuse to replace an existing App signed with a different certificate; they do not generate or rotate certificates, change keychain items or access policies, or reset system permissions. A configured dedicated signing keychain is unlocked before use.

To update only GUI resources in an existing package, run this on the host after preparing its container:

```bash
make ui-update UI_PACKAGE=bin/macos-arm64
```

For a separate worktree, also pass its `CONTAINER_NAME`. Select `bin/win64` or the generated Linux directory for those packages. macOS resource replacement runs on the host so signing can access its Keychain. Reload with **Cmd+Shift+R** on macOS or **Ctrl+Shift+R** elsewhere.

A GUI resource update does not replace TUI, Session, Kernel, or native launchers. Changes to those components or bundled product documentation need the corresponding build and a restart. See [update behavior](distribution.md#updates-and-configuration-changes).

### Headless Linux packages

Run these commands in the Debian development container. Prepare the extra Rust target once per container and the CLI SDK once per target cache. The setup script verifies Zig 0.14.1, uses the configured Debian package indexes and extracts the other architecture's D-Bus development files into the build cache.

```sh
bash scripts/prepare-linux-cli.sh
bash ./build.sh --stage package-linux-cli
```

This stage shares the protocol and Session outputs and builds the CLI, Kernel and SSH Web Host for x64 and ARM64 with a glibc 2.28 target. It defaults to the core profile with no preinstalled native plugins or bundled Skills. It checks each binary's architecture and required glibc versions before writing the archive and SHA-256 file. The desktop compiler, Node.js bundle and AppImage updater are unchanged. A Linux release checks for the SDK before merging and selects both `package-linux` and `package-linux-cli`. Include both minimal archives, their checksums and the [server prerequisites](distribution.md#linux-cli-and-ssh-host) in both languages in the release notes.

For each architecture, verify the checksum and archive contents on a clean glibc 2.28 system. Exercise missing and old Node.js before allowing any session writes. Run the SSH connection in the installation guide, open a remote file, change it on the server and reconnect. Check both the updated preview and the earlier conversation. Record the operating system, CPU, Node.js version and provider used.

### Windows Authenticode signing

On the **first** signing host, use Python 3 and OpenSSL to create the local Windows publisher. The command prints the public certificate fingerprint. Running it again shows the existing identity.

```bash
python3 scripts/windows_signing.py init
make shell
# Inside the development container
bash ./build.sh --stage package-windows
```

The default host directory is `~/.config/achbit/windows-signing`. For a different location, export `ACHBIT_WINDOWS_SIGNING_DIR` on the host before initialization and `make shell`. The project container mounts this directory read-only at `/run/secrets/achbit-windows-signing`.

On another authorized Mac, Linux host or Windows WSL2 distribution, restore the same `publisher.pfx` (encrypted private key and certificate), `password` and `publisher.crt` (public certificate) to the host directory **before** running `make shell`. Keep the profile and its backup in private storage outside the checkout. Protect access to both the PFX and its password. Only the public certificate is needed on a verification machine.

The normal Windows package requires the profile. The build strips and signs each Achbit runtime EXE, builds the ZIP and NSIS installer from those signed bytes, and signs the NSIS uninstaller and final Setup. It verifies each signature against the profile before publishing. The bundled offline workspace Git is signed with the runtime; its full Git/zlib sources, patch and rebuild script ship in `licenses/windows-workspace-git`. Only the first Windows build needs to fetch the pinned source archives; cached inputs are verified each time. On Windows, test an extracted normal package with `python scripts/tests/windows-bundled-git-cli.py --artifact <win64> --commit <full-source-commit>`; the fixture checks the default executable hash inside LPAC without changing PATH. Node and the WebView2 loader retain their original bytes. Runtime-only builds, Debug packages and single-helper rebuilds use the profile when mounted and can be built unsigned without one. A configured but incomplete profile fails the build.

Local signing works offline. To request an RFC 3161 timestamp, set `ACHBIT_WINDOWS_TIMESTAMP_URL` to your TSA URL in the build environment. A timestamp service failure stops the signed build. Generate Tauri update signatures after the final signed installer has been produced.

On an isolated Windows test machine, compare the signer's `Thumbprint` for the installer and each installed or extracted Achbit EXE with the public certificate. A clean Windows system can report `NotTrusted` for a local self-signed certificate. A test machine that explicitly trusts that certificate can verify `Valid`. The build does not install trust on user devices.

```powershell
$files = @(Get-ChildItem .\bin\win64\*.exe) + @(Get-ChildItem .\bin\Achbit-*-win64-setup.exe)
Get-AuthenticodeSignature -FilePath $files.FullName | Select-Object Path, Status,
    @{Name='Thumbprint'; Expression={$_.SignerCertificate.Thumbprint}}
```

## Automatic application updates

The native GUI uses `tauri-plugin-updater` with a static GitHub Releases feed. The public verification key is compiled into `shells/achbit-gui/src-tauri/tauri.conf.json`; its production endpoint is `https://github.com/Achbite/Achbit/releases/latest/download/latest.json`. No application server is required. The first updater-enabled version must be installed manually by clients running 0.6.62 or earlier.

To announce highlights after an upgrade, match the release version in `config/ui/release-announcement.json` and set its announcement type to `whats-new`. Supply an English and Simplified Chinese title and summary, and place the bilingual notes in `docs/releases/<version>.md` under the `## English` and `## 简体中文` headings. The feed generator opts in only the matching release. A different version or an omitted declaration produces a quiet update. The desktop presents the matching packaged text once after a successful update and its first visible launch.

Package stages retain the normal archives/installers and add the updater's installation units:

| Feed target | Updater asset | Initial installation |
| --- | --- | --- |
| `darwin-aarch64` | `Achbit-<version>-macos-arm64.app.tar.gz` | Current-user PKG or an App in a writable directory |
| `windows-x86_64` | `Achbit-<version>-win64-setup.exe` | Per-user NSIS Setup |
| `linux-aarch64` / `linux-x86_64` | Corresponding `.AppImage` | Executable AppImage in a writable directory |

On macOS, Tauri checks, downloads and verifies the signed archive; Achbit stages the complete App beside its installation and owns bundle replacement. A failed replacement restores the previous App before restarting. If restoration fails, the backup and both errors are retained, and further updates and automatic restart stop until the installation is recovered. No administrator prompt is needed for the supported writable installation.

The Mac App contains the separately signed Computer Use helper in `Contents/Helpers`. The PKG installs in `~/Applications`, with wrappers in `~/.local/bin`. NSIS accepts Tauri's silent update and relaunch arguments; it waits for the installation lease and replaces only entries in `package-files.json`. Linux tar archives remain manual-update products. GTK/WebKitGTK and other existing system-library requirements still apply.

After building the intended release targets, sign their updater assets and create the feed on the host (the signer delegates to the configured Docker container). The following example includes the Linux architecture produced by an ARM64 development container:

```bash
release_version=$(python3 scripts/version.py show)
python3 scripts/package-updates.py sign \
  "bin/Achbit-${release_version}-macos-arm64.app.tar.gz" \
  "bin/Achbit-${release_version}-win64-setup.exe" \
  "bin/Achbit-${release_version}-linux-arm64.AppImage"

python3 scripts/package-updates.py manifest \
  --base-url "https://github.com/Achbite/Achbit/releases/download/${release_version}" \
  --artifact "darwin-aarch64=bin/Achbit-${release_version}-macos-arm64.app.tar.gz" \
  --artifact "windows-x86_64=bin/Achbit-${release_version}-win64-setup.exe" \
  --artifact "linux-aarch64=bin/Achbit-${release_version}-linux-arm64.AppImage" \
  --output bin/latest.json
```

The development image installs a launcher for `appimagetool`. Only its first use for Linux packaging downloads the pinned binary. The launcher resumes interrupted downloads and verifies the SHA-256 digest before use. The cache lives in `$CARGO_TARGET_DIR/appimagetool/<version>/` and survives development container recreation. Run `appimagetool --version` inside the container to populate it ahead of time.

The AppImage runtime is a separate input. `package-updates.py` first uses `ACHBIT_APPIMAGE_RUNTIME` when explicitly set, otherwise an architecture-matching `.build-cache/*/runtime-<arch>` file if present. With neither, appimagetool retains its normal download behavior. An invalid explicit path fails instead of silently selecting another runtime. For host activation of the submission script, the explicit runtime must be inside the mounted checkout; the script maps it to its container path.

Keep the private signing key outside the checkout. The local signing command reads `TAURI_SIGNING_PRIVATE_KEY` or `TAURI_SIGNING_PRIVATE_KEY_PATH`; its macOS default is `~/Library/Application Support/Achbit-build/updater.key`. CI can supply the same key and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` through secrets. Back up the existing key: changing the compiled public key does not make already-installed clients trust a new private key.

Prepare a draft using the [bilingual release rules](#bilingual-releases). Upload each selected installer or archive, the updater assets and signatures, and `latest.json`. After checking the draft and packaged guides, publish it and mark a stable Release as latest. The feed must name only available platform assets. Its version and URLs identify the new product; publishing an empty or partially uploaded feed is not a completed release. Signing and manifest creation do not themselves push or publish anything.

The GUI checks after startup and every 30 minutes when the saved `gui.autoUpdate` preference is enabled (the default). Turning it off prevents scheduled checks and automatic installation; manual checks remain available from About Achbit. After verifying the download, it waits for input in the Achbit window to be idle for 15 seconds and for unsaved settings to be resolved. Activity in other applications does not reset the timer. Clicking the ready update arrow requests installation immediately. If the Host reports active Session or Kernel work, the GUI asks for confirmation before stopping it; unresolved settings and IME input also require confirmation. Cancelling the dialog leaves the task running. Confirmation uses the normal Session cancellation and settlement path, drains owned resources, and restarts into the downloaded update. Transient GUI loading flags and a persistent Host do not silently block a confirmed manual update. Automatic Host preparation gates new external work and checks Session activity, Kernel work and connected clients. Manual preparation still gates admission and rechecks actual work before shutdown. A filesystem lease covers other CLI/TUI/Host processes using the same installation, even with different user roots. Manual updates stop the owned Host before waiting for its clients to release that lease; an independent instance that keeps the installation open is reported explicitly. Automatic installation is owned by a local GUI with a managed Host. SSH and connect-only windows do not initiate an installation; close them before updating the local installation. A persistent Host blocks automatic installation until explicitly stopped. Only after preparation and a confirmed Host shutdown does the updater replace program files. Drafts and view state are restored before React mounts; Session facts are reloaded from the existing store.

For a local macOS Debug upgrade, build two distinct versions through the existing Docker/native bridge:

```bash
release_version=$(python3 scripts/version.py show)
ACHBIT_BUILD_VERSION="${release_version}-debug.1" bash ./build.sh -debug --stage package-macos
# Preserve this bin/debug/macos-arm64 in a separate test installation.
ACHBIT_BUILD_VERSION="${release_version}-debug.2" bash ./build.sh -debug --stage package-macos
```

Sign the second App archive and serve it with a generated static feed from a loopback-only HTTP server. Give the first Debug App a temporary home as described in [macOS desktop checks](#macos-desktop-checks). Set both `HOME` and `CFFIXED_USER_HOME` to that directory before launching it directly with explicit `ACHBIT_USER_ROOT`, `ACHBIT_DEFAULT_WORKSPACE` and `ACHBIT_DEBUG_UPDATE_URL`, then use `achbit-debug attach` with that state root and an absolute test-workspace path. This exercises the normal desktop-resident Host and its automatic update eligibility. `achbit-debug launch` intentionally creates an explicitly persistent Host and therefore does not test desktop residency or automatic update eligibility; a confirmed manual update can stop that Host. Debug updates are disabled unless the loopback endpoint is explicitly supplied; production builds do not read that override. Current local Debug packaging supports this updater chain on macOS; Windows Debug ZIPs are not NSIS update assets.

## Debug control for iteration

Build the isolated Windows or macOS product through the same container/native packaging entrypoint:

```bash
bash ./build.sh -debug
# Select Windows explicitly:
bash ./build.sh -debug --stage package-windows
```

Explicit `-debug` mode selects available Windows and macOS targets when no stage is given. Windows writes `bin/debug/win64` and a ZIP containing `Achbit-Debug.exe` and `achbit-debug.cmd`; macOS writes `bin/debug/macos-arm64` and its archive containing `Achbit-Debug.app` and `achbit-debug`. Both use a distinct application identity and user root and generate no installer or global command. Linux Debug stages explicitly report unsupported. Normal package stages retain their ordinary output directories and installers. Building either output does not update an already running application or Host.

Use the [Debug CLI guide](debug-control.md) with an explicit test workspace and state root. Call tools and UI actions directly; use one pushed observation stream only for Session/Provider task tests. Debug verification does not automatically add real-model, ordinary CLI/TUI or installer acceptance. Ordinary Session timing is available in both normal and Debug builds.

For historical-session latency, measure process startup, navigation readiness and first session activation separately against the same isolated data snapshot. History replay uses the shared Session reducer with indexes scoped to that replay. Resource and artifact previews use the journal's resource fields and the same Session decoders and revision rules, without rereading model context or retaining a persistent projection cache. Concurrent identical previews share only the pending read; each caller receives independent output. Debug action completion and frame observations are distinct from a physical screen-paint measurement.

In the desktop GUI, each window retains at most six visited conversation views. A Session change invalidates data; it is not a transcript delta. Under continuous observation, changes to a retained live Session coalesce on one background reader without changing visit order. Unvisited Sessions are not prefetched. A return shows the latest admitted view immediately and verifies live controls against the original target; it can join an in-flight read of that same Session. An observation gap or a replaced catalog identity retires the retained views it affects.

Function-tool usage travels with the active wire declaration and its prepared binding. A selected Host product component can contribute stable text to that declaration with `SessionProductComponent.toolGuidance`. On-demand resources use a `contributionId` to join the originating user message or tool result; the journal model view freezes that contribution once sent. Skill entry paths follow the same message/result path, so selecting or reading a Skill does not rewrite core tool declarations. The contributor receives the tools in the current stage and is shared by the main request and compaction. Tool availability, schemas and authorization remain owned by their existing producers.

Product guides are ordinary Markdown files under `productDocsPath`. When selected, the product operations component contributes an on-demand documentation index using the run’s actual product guide directory, including the plugin interface guide under `../plugins/README.md`. The component also supplies Shell resource details on a successful built-in file read of the installed operations.md guide. Search and read the guides with Shell; packaging copies `docs/product` into runtime resources. Built-in Skills/references remain registered in `local_agent_product_tools.rs`. Rebuild/restart the owning Host after changing bundled resources. Keep long-lived guidance separate from task receipts.

Project Skills need no registration: `local_agent_plugins.rs` scans each bound workspace directory and its ancestors for `.agents/skills` and `.achbit/skills`, nearest directory first, and admits `<name>/SKILL.md` bundles or flat `<name>.md` files whose frontmatter declares `name` and `description`. Run preparation captures the bound directories on the prepared record so a tool-view refresh resolves the same catalog; files are re-read per catalog build, so an edit applies to the next search. The GUI plugin picker and Settings list user-level registrations only.

### Windows workspace Shell backends

[Issue #154](https://github.com/Achbite/Achbit/issues/154) compares LPAC with [MXC 1.2.0](https://github.com/microsoft/mxc/releases/tag/v1.2.0) ProcessContainer. LPAC remains the default. Normal and Debug Windows builds both include MXC. Only experimental Debug packages may add the private MSYS2 runtime. The SDK uses file locking APIs unavailable in the default Rust 1.88 toolchain. The development image installs Rust 1.93.0 alongside the default. For an older image install it once before building.

```bash
rustup toolchain install 1.93.0 --profile minimal --target x86_64-pc-windows-gnu --no-self-update
bash ./build.sh -debug --stage package-windows
```

On Windows, use a disposable account for acceptance. The following comparison starts a fresh headless Debug Host for each backend, uses a local fixture provider and the same temporary repository, and writes private receipts under the printed QA directory. It resets the fixture LPAC grants when done. Run from the checkout in PowerShell.

```powershell
python -B scripts/tests/windows-mxc-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD)
```

Use `--shell windowsPowerShell` for Windows PowerShell 5.1. Add `--installed-tools` to compare the local Git for Windows, Git Bash as a subprocess, Node and .NET SDKs. The fixture requires PowerShell 7 for DACL observations. It records DACLs before the run, after Host shutdown and after fixture cleanup. A difference after cleanup fails the comparison even if all Shell commands pass.

On Windows, select the backend in Settings under Permissions. `agent.windows.sandbox` defaults to `windows-lpac`. Changes apply to new native runs. Restores use the recorded backend. WSL projects continue using the Linux worker. In Debug only, setting `$env:ACHBIT_DEBUG_WINDOWS_SANDBOX = 'windows-mxc'` or `'windows-lpac'` before launching a new isolated Host pins the backend for that Host and hides the selector. Remove the variable and restart to use the preference again. The command-line status probe uses the environment or platform default. Verify the actual backend in the individual Shell receipts.

Test the preference through a fresh local Host using PowerShell 7. This checks the default and rejects invalid values, selects MXC, starts a second Host, runs one offline workspace command, then switches back to LPAC. The test accepts either a normal runtime or an extracted Debug archive. It uses synthetic data and a local provider.

```powershell
python -B scripts/tests/windows-sandbox-settings.py --artifact bin/win64 --commit (git rev-parse HEAD)
python -B scripts/tests/windows-sandbox-settings.py --artifact bin/debug/win64 --commit (git rev-parse HEAD)
```

For the optional [private Git Bash runtime](../third-party/windows-git/experiments/README.md), set `ACHBIT_DEBUG_MSYS2_DIR` to the absolute path of the staged input in the container, together with `ACHBIT_DEBUG_WINDOWS_MXC=1`. Test the extracted Debug ZIP with the following command. It sets the backend through a disposable profile, leaves the Bash path empty, exercises Git, jobs, terminal input and timeout cleanup, and counts 32 MiB in a paced pipeline.

```powershell
python -B scripts/tests/windows-mxc-msys2-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD)
```

PowerShell needs Win32k for startup on the tested system. This experiment keeps the MXC container desktop isolated with clipboard and input injection disabled. When PowerShell cannot resolve the ancestors of an approved working directory, the launcher initializes a process-local `Workspace:\` drive there. The OS working directory and `$PWD.ProviderPath` still identify the real directory. Scripts relying on `$PWD.Path`, parent traversal or drive-qualified paths may behave differently.

MXC requires native ProcessContainer with explicit deny paths and no DACL augmentation. The policy denies the workspace parent and admits the more specific authorized paths. The PowerShell drive maps absolute locations inside its root back to the FileSystem provider. For a native program, launch it in the selected directory. An existing process can still encounter [Windows error 5 on read-only directory changes](https://github.com/microsoft/mxc/issues/1467). Unsupported requests fail without retrying on LPAC, Host or WSL.

The [PowerShell 7 helper](product/execution-environments.md) supplies `ProcessStartInfo.WorkingDirectory` and a literal argument vector inside the existing MXC process tree. It does not change policy or grant access. The native test records the OS result separately from the checks for child startup, argument preservation, ConPTY input, timeout cleanup and denied paths.

LPAC retains its existing one-call tag directory lease. MXC uses a separate create-only transaction. The reviewer sees the command, ref and lock paths. The approval binds the four directory identities and an exact commit. A disposable Git database in offline MXC uses only the packaged Git executable and read access to the object store. After successful verification the kernel publishes one new loose ref by renaming an exclusive lock without replacement. It never runs the supplied shell text for this operation. The transaction does not run repository hooks, write reflogs, sign tags or fetch missing objects. Use a repository with ordinary SHA-1 files refs and no requirements for those features. See [the accepted inputs](product/execution-environments.md).

Run the following checks against an extracted MXC Debug ZIP. The fixture swaps its tags directory while approval is pending and denies the new decision. The LPAC reset comparison above also checks inheritance and cleanup after a real session.

```powershell
python -B scripts/tests/windows-mxc-tag-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD)
python -B scripts/tests/windows-mxc-tag-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD) --shell gitBash
```

The external agent CLI has its own execution contract.

For a single `terminal.stdin` call the kernel owns a ConPTY and launches a short-lived copy of itself in an invocation Job. A private pipe carries the prepared request. The worker starts the Shell through MXC using inherited console handles and returns startup and exit results separately from the merged terminal output. Ordinary calls use MXC pipes with stdin closed.

The terminal owner catches its own Ctrl+C event so it can report the child's exit. MSYS dispatches terminal signals to the foreground job. Pasting Ctrl+C as the first input byte can interrupt startup before a script installs its trap. To test interactive signal handling, send the key after observing the foreground process's output on a live pseudoconsole. The one-call input field cannot synchronize on a prompt.

Build the opt-in [foreground signal test](../crates/achbit-kernel-runtime/tests/windows_mxc_terminal.rs) in the container. Use the exact executable printed by Cargo, copied to a temporary Windows directory. In PowerShell set `$probe` to that executable and `ACHBIT_MXC_TEST_PACKAGE` to the extracted package root. The test connects to the short-lived terminal worker and checks the private control replies separately from terminal output. This complements the full Host session test.

```bash
cargo +1.93.0 test --target x86_64-pc-windows-gnu -p achbit-kernel-runtime --test windows_mxc_terminal --no-run
```

```powershell
$env:ACHBIT_MXC_TEST_PACKAGE = (Resolve-Path bin/debug/win64).Path
& $probe --ignored --exact foreground_signals --nocapture
```

Normal builds ignore the Debug proxy and backend environment overrides. To test a trusted local HTTP proxy in Debug, set `$env:ACHBIT_DEBUG_MXC_PROXY = 'http://127.0.0.1:PORT'` with the actual listener port before starting a new MXC Debug Host. This opts approved workspace network calls into [MXC proxy-only mode](https://github.com/microsoft/mxc/blob/v1.2.0/docs/backends/process-container/networking.md). Only a numeric port from 1 through 65535 is accepted. URLs containing credentials, paths other than a trailing slash, queries or fragments fail before launch. Offline calls stay offline. Remove the variable before starting another Host to restore the previous direct policy.

For a listener with a Windows identity, also set `$env:ACHBIT_DEBUG_MXC_PROXY_PEER` to the proxy's package family name or AppContainer profile. The Debug Host sends it as `allowedProxyPeer`, keeps `hostLoopback` denied and retains the exact destination address and port. A peer without an endpoint, an empty peer or a peer containing whitespace is rejected. A mismatched identity can result in a connection timeout. There is no retry with a different policy. Remove both variables before returning to direct mode.

Omitting the peer selects the identity-less development mode, which requires the corresponding MXC capability and requests host loopback. Windows couples private network client and server capability. In both modes MXC restricts outbound connections to the proxy endpoint. The proxy is responsible for destination policy. Use a trusted, isolated listener. A family or profile identifies a group of processes and does not pin a particular executable or PID. The Host does not start a proxy or change system settings. The SDK supplies HTTP_PROXY and HTTPS_PROXY and clears competing proxy and bypass variables for the call.

Run the following checks in PowerShell from the checkout root. The first two use temporary local HTTP services. The third exercises cancellation, cleanup and restart of a managed terminal job in the Debug GUI.

```powershell
python -B scripts/tests/windows-mxc-proxy-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD)
python -B scripts/tests/windows-mxc-proxy-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD) --invalid
python -B scripts/tests/windows-mxc-proxy-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD) --peer-mismatch
# Optional, requires Microsoft Store PowerShell and its pwsh app execution alias
python -B scripts/tests/windows-mxc-proxy-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD) --packaged-peer
python -B scripts/tests/windows-process-recovery-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD) --mxc-terminal
```

#### Windows endurance and background job recovery

Use a separate extracted MXC Debug package. These headless tests use synthetic inputs and a loopback provider. The endurance test creates 100,000 tracked files and runs LPAC first, then MXC on the same tree. Allow over an hour for the two 30-minute workloads, setup, checks and ACL restoration. Read `evidence/endurance.json` under the printed test root for timings, handle samples and DACL comparisons. A cold measurement is the first shell request after Host startup. Timings include dispatch through the terminal receipt. They do not measure a cold disk cache. Keep detailed receipts local.

```powershell
$pkg = @('--artifact', 'bin/debug/win64', '--commit', (git rev-parse HEAD))
python -B scripts/tests/windows-mxc-native-debug.py @pkg
python -B scripts/tests/windows-mxc-stability-debug.py @pkg --files 100000 --seconds 1800 --repeats 12
foreach ($backend in 'windows-lpac', 'windows-mxc') {
    python -B scripts/tests/windows-process-interleavings-debug.py @pkg --headless --backend $backend
    python -B scripts/tests/windows-process-recovery-debug.py @pkg --headless --backend $backend --descendant
    python -B scripts/tests/windows-process-recovery-debug.py @pkg --headless --backend $backend --descendant --terminal
}
```

The recovery test stalls the control path, retries cancellation on the original Host, observes both workers exiting and checks the archive after a clean restart.

For managed native Windows workspace shells, a dedicated process holds the sandbox handles. It claims a single authorized invocation over a private pipe. Closing the Host end cancels the job. The owner can finish process cleanup, archive the output and remove scratch after an ungraceful Host exit. A subsequent Host can use this result only while finalizing an accepted cancellation. It matches the original session, run, call, attempt, job, backend and latest active journal revision against the immutable ToolRecord. A successful release retires the temporary record. History reads perform no recovery. Commands and grants are never replayed.

The following fixture deliberately terminates its own disposable headless Host while a job is parked. It checks both original process handles, one terminal update and release before settlement. Add `--terminal` for ConPTY. With `--fault missing`, `--fault wrong` or `--fault incomplete` the fixture deletes, mismatches or removes a cleanup fact from its own transient record. Each fault must yield `managed_process_cleanup_unconfirmed` and keep the run in `releaseFailed`. Loss of both the Host and its execution owner can also leave an unconfirmed run. WSL and Host-scope commands keep their existing lifecycle.

```powershell
python -B scripts/tests/windows-process-host-loss-debug.py @pkg --simulate-host-loss --backend windows-mxc
python -B scripts/tests/windows-process-host-loss-debug.py @pkg --simulate-host-loss --backend windows-lpac --terminal
foreach ($fault in 'missing', 'wrong', 'incomplete') {
    python -B scripts/tests/windows-process-host-loss-debug.py @pkg --simulate-host-loss --backend windows-mxc --fault $fault
}
```

#### WSL execution and loopback checks

Build the Linux worker for the distribution's architecture. For an x86-64 Ubuntu project the following commands run in the development container. The standalone Linux product also includes the worker, CLI and Node runtime.

```bash
cargo build --release -p achbit-kernel-daemon
install -Dm755 target/release/achbit-kernel-daemon bin/debug/wsl-x64/achbit-kernel
# Optional complete Linux runtime in a separate output directory
ACHBIT_OUTPUT_DIR="$PWD/bin/wsl-experiment" bash ./build.sh --stage runtime-linux
```

Use a WSL2 distribution with working Bubblewrap, Git, Python 3 and bidirectional IPv4 loopback. From PowerShell at the checkout root, set the worker path to the Linux view of the built executable.

```powershell
$worker = wsl.exe -d Ubuntu --exec wslpath -u (Resolve-Path bin/debug/wsl-x64/achbit-kernel).Path
python -B scripts/tests/windows-wsl-debug.py --artifact bin/debug/win64 --commit (git rev-parse HEAD) --distribution Ubuntu --worker $worker
```

The fixture uses a temporary Windows Host and an explicit WSL project. Add `--native-backend windows-mxc` to check that an MXC-enabled Host still selects the Linux worker for that project. It verifies Git at the root and in a Unicode subdirectory, an offline call, one approved HTTP request through a Windows loopback proxy with a callback to WSL, the next offline call, terminal input and timeout handling. Both listeners use dynamic ports on `127.0.0.1`. The fixture does not change the system proxy, firewall, WSL configuration or port forwarding.

To run the Host and CLI in Ubuntu as well, use the complete runtime. Run this existing local-provider integration check in the distribution, at the repository root.

```bash
runtime="$PWD/bin/wsl-experiment/linux-x64"
PATH="$runtime/node/bin:$PATH" ACHBIT_E2E_SCRATCH=/tmp \
  ACHBIT_E2E_DAEMON="$runtime/achbit-kernel" ACHBIT_E2E_CLI="$runtime/achbit-cli" \
  ACHBIT_E2E_TUI="$runtime/achbit-tui" ACHBIT_E2E_SESSION_BRIDGE="$runtime/session-core/dist/sessionServiceBridge.js" \
  python3 -B scripts/tests/workspace-shell-cli.py
```

### Loop assembly

The standard driver follows the request → tools → follow-up/settlement shape of [PI's agent loop](https://github.com/earendil-works/pi/blob/main/packages/agent/src/agent-loop.ts). `local-agent/loop.ts` owns orchestration and terminal recovery. `loopProvider.ts` owns stream interpretation, `loopTools.ts` owns Kernel dispatch/cancellation, `loopTurn.ts` owns control and answer settlement, and `loopContext.ts` owns request budgets and optional summaries. `loopCapabilities.ts` owns per-turn implementation leases. Existing journal facts, execution identities and resource ownership remain authoritative.

`SessionConfigurationRegistry` instantiates only the selected context, controls and compaction implementations. `AgentLoopRegistry` selects installed drivers; it does not load code from model-supplied paths. This follows the service ownership and explicit composition separation in [DeepSeek Harness](https://github.com/deepseek-ai/deepseek-harness/blob/master/docs/architecture.md), using Achbit's existing registries rather than another plugin runtime.

A minimal read-only `AgentRecipe` is:

```json
{
  "runner": { "id": "standard", "parameters": { "toolExecution": "parallel" } },
  "configuration": {
    "context": { "id": "coding" },
    "compaction": { "id": "none" },
    "controls": { "id": "none" }
  },
  "tools": { "kernel": ["fs.read"], "controls": [], "plugins": false },
  "productComponents": []
}
```

Add the available shell, `fs.edit` and `fs.write` to the selected Kernel tools when the task needs them; the existing permissions still apply. The coding context exposes their actual read/shell/edit/write wire names and generates guidance only for the declared tools, following [PI's tool-aware prompt assembly](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/src/core/system-prompt.ts). Add `controls: {"id":"standard","parameters":{"optionalTools":["todo.update"]}}` and select `todo.update` in `tools.controls` for progress. Select `compaction: {"id":"summary"}` for context summaries. The default product assembly also includes the existing Plan, interaction, Session, artifact and agent components according to the recipe and permissions. Context admission, cancellation and durable recovery remain active in the minimal assembly. The minimal preset uses `controls=none`, `compaction=none` and `productComponents=[]`; manual Plan requires explicitly installing its controls. The standard driver's `toolExecution=parallel` policy follows PI's batch scheduling: ordinary calls may overlap, only same-file mutations queue, and a failed predecessor does not skip its successor. Omitted `toolExecution` retains the full product's bounded, ordered file phases.

For file inputs, keep the `workspace` and `path` from the same user-message reference; a display name is not an address. A text `read` beyond EOF fails with `text_read_range_beyond_end` and reports the requested position, `lineCount` and `fileSizeBytes`; starting exactly at the byte boundary remains valid. When a page ends inside a UTF-8 line, use `nextByte` as `startByte`, not a guessed line number. A truncated shell result keeps stdout and stderr separate and reports `outputRecovery` for its preview. Where a reader is declared, use the supplied read arguments for the original archive, not a second execution. These addresses do not grant file, network or Host access.

All contexts use one ordered system-prompt composer: preamble, tools/rules, docs, selected response/product/environment additions, project_context and cwd. The core factory, tool guidance and documentation index each own shared base sentences; full-context details are inserted between those sentences or sections rather than replacing a minimal prompt with another copy. Coding context selects the base, while individual product and callable-tool capabilities can still insert their own contributions independently. Each selected product retains its contribution identity. Extension tool guidance stays in its tool declaration, and Skill locations stay with their originating selection/activation messages; dynamic activation does not rewrite the system prefix. Project contents use the same wrapper, with scope guidance inserted for the full context. Achbit identity, actual paths, captured Kernel scope descriptions and parameter limits remain authoritative. Both contexts project tools through the same binding-to-model path: captured Kernel operation text and schema, actual Shell scope/platform facts, then coding field aliases or full optional fields. Disabled Host execution removes its request field; an ungranted but requestable scope remains available. Third-party descriptions and dynamic guidance retain their existing owners.

Provider wire policy is resolved from the captured protocol/provider/model, never the context strategy. Responses routes use their supported instruction role, stateless and cache metadata; DeepSeek retains system-role authority and omits its documented ignored metadata. Session's coding codec, not a Provider wire flag, selects coding-only truncation feedback. Native Anthropic content keeps individual thinking/signature, redacted and tool-use blocks in the existing Provider turn and journal. Tool outcome is separate from text and maps to the protocol's error indicator where available. Actual reasoning output counts are optional subsets of total output, with aggregate coverage; missing counts remain unknown. Shared thinking rules in `userspace/protocol/src/modelThinkingPolicies.json` drive the existing model selectors and Kernel controls, including manual/adaptive Anthropic modes and Ollama levels. Unknown/unsupported choices retain errors rather than being silently clamped.

A coding Agent response truncated with identifiable tool calls records a failed attempt and failed turn with rejected raw inputs; none execute. Their error results feed a fresh request. Text-only truncation and other failures retain ordinary termination. This is a new logical request, not a transport retry or a claim that the truncated response completed.

For focused configuration debugging, `context-management.test.mjs` exercises bare read → result → answer, then adds controls and summaries through the same registry. `provider-stages.test.mjs` checks narrowed tool stages; `subagent-configuration.test.mjs` checks recipe propagation. Inspect `context.composed`, `provider.attempt.updated`, tool results and `run.finishing`/`run.settled` in that order. A live managed process continues to belong to its owner; an assistant answer does not transfer process ownership or prove that the run has finished.

### Shared UI components and regions

Built-in GUI controls are registered in `userspace/gui/src/ui-components/index.ts`. Feature code imports from that catalog, first reusing existing controls and variants, then composing specialized controls, and only then registering new primitives. Registration retains the original React component identity. Geometry and interaction states belong to shared styles; business callbacks, localized copy and `useUiOwner` identities remain with their existing owners. See the [component guide](../userspace/gui/src/ui-components/README.md).

[`config/ui/plugin-slots.json`](../config/ui/plugin-slots.json) defines the public display slots and their roles. Host manifest checks and development discovery use this catalog. The GUI derives slot types, built-in region fallback and settings contribution rules from it. See the [frontend layers and component naming guide](../userspace/gui/src/ui-components/README.md#framework-layers-and-entry-points) for the source owners and registration paths.

### UI ownership declarations

New independently owned GUI controls use `useUiOwner('stable.semantic.name')` and spread `identity.part('trigger')` (or another local part) onto existing DOM elements. Keep the same instance on Portal roots, use different part names for distinct controls, and do not insert layout wrappers for diagnostics. Owners are not plugin slots or Session identities. Existing `UiRegion` / `UiPluginSlotView` boundaries are marked without changing their replacement scope; unmarked plugin internals inherit the region identity but explicitly report `plugin-internal-unmapped` implementation coverage, along with the current renderer identity. Build-time source extraction validates unique explicit owner declarations; repeated mounted instances are legal. Debug uses the existing registry and surface actions, not a second business store or model tool.

## Checks

TCRs, per-run acceptance reports and temporary preview/export scripts belong in ignored task output directories such as `.build-cache/` or `.task-artifacts/`. Keep them out of versioned product documentation and build tooling. Before a necessary test change, document its purpose and coverage in a TCR; preserve the existing assertions and failure semantics.

Run these inside the development container:

```bash
bash ./test.sh required   # Rust, build behavior, shared TS, TUI launchers, Session, GUI contracts/types
bash ./test.sh cli        # Required checks plus CLI → Session → Kernel integration
bash ./test.sh full       # Complete registered suite, including shared shells and document output
```

`bash ./test.sh static` checks version consistency, shell syntax and Git whitespace and can run on the host. A container snapshot without accessible host-owned Git metadata reports that diff check as skipped; run it on the host separately. Skipped checks are not passing checks.

`required` and the profiles above it run `cargo check --all-targets` for the Windows native packages (`x86_64-pc-windows-gnu`) when the GNU cross toolchain and Rust target are installed. This checks the Kernel, Host, CLI and TUI, including Windows-only tests. Running those tests still requires Windows. A container without that toolchain reports the cross-build as skipped. The Windows build stages compile the Tauri shell separately.

On Windows, `node --test scripts/tests/windows-installer.test.mjs` executes the replacement script with Windows PowerShell 5.1 against disposable installations. It covers fresh installation, upgrades, ownership preservation, and rollback. The cross-volume case requires the checkout and TEMP to be on different volumes; otherwise that case reports a skip.

The end-to-end suite uses local fixture providers; its results do not establish real-provider connectivity or native desktop behavior. For explicitly requested standard-package/installer acceptance, use the target package for a real CLI conversation and TUI/GUI startup. A Debug test package alone does not require those checks. Documentation-only changes use static and content/link checks without rebuilding the runtime.

The native GUI has a separate Cargo workspace at `shells/achbit-gui/src-tauri/Cargo.toml`. Windows dedicated-console font verification requires an interactive Windows desktop: set `ACHBIT_TEST_TUI_FONTS` to the extracted terminal TTF directory and `ACHBIT_TEST_TUI_RESULT` to a new receipt path, then run `cargo test -p achbit-tui windows_terminal::tests -- --include-ignored --test-threads=1`. It creates its own console and checks the bundled families and system font; ignored tests or an earlier receipt do not establish a new result.

### Plugin checks

For a plugin change, start with the kind and public identity in the active checkout's `docs/plugins/README.md`. For CLI tools and MCP, follow discovery, conversation selection, the binding prepared for a model request and the actual tool call. For a Skill, follow selection and the guidance available to that request. For a hosted service, follow registration to the supervised process and its reported startup or failure. For a display plugin, follow Host registration to the window that applied the module and the view that used it.

If a registration change can affect active consumers, trace one existing consumer and one new operation against their respective identities. Check which request or view still owns work, which subsequent binding sees the change, and who releases the old resource. Where behavior depends on stable identity, exercise the addition or removal of an unrelated plugin. Where a change spans persistence and a live process, inspect both after failure. A permission decision belongs to the execution boundary. Report what the saved settings, runtime and consumer each observed before proposing a change to a public contract.

Build the plugin entry with its own dependencies, then import its directory or manifest into an isolated Debug instance using the [plugin interfaces](plugins/README.md). Exercise discovery, the affected invocation or service handshake, and owned-resource cleanup. For service lifecycle changes, check port release and the intended persistent state across restart. Use [Debug control](debug-control.md) for direct tool/UI operations; a plugin using an existing protocol does not require unrelated platform checks.

### macOS desktop checks

When testing a copy of the release GUI, give the child process a temporary `HOME`, set `CFFIXED_USER_HOME` to that same directory and use a fresh `ACHBIT_USER_ROOT`. Verify that WebKit creates its store under the temporary home. Changing only `HOME` and `ACHBIT_USER_ROOT` can leave two copies with the same bundle ID sharing local storage. An empty test workspace can then clear the daily window's read markers.

For the Kernel PID in the connection record, compare the regular file returned by `proc_pidpath` with the packaged executable by device and inode. macOS may return the hard link `shell-owner.image`. Fail if file identity cannot be verified, and check the service name, PID, instance ID and authenticated health before using the connection.

### Windows desktop checks

Choose the capture, UI Automation or physical-input route affected by the change. Record the initial state, action and resulting state before a reload or another driver changes the target. CDP reads may corroborate desktop input; CDP mutations do not exercise Windows mouse or keyboard input. Check preview feedback or stop/release behavior only when it is part of the change.

For an external Chrome experiment, use an owned instance with a unique profile and task-scoped temporary directory. A browser that outlives a Shell call must not depend on that call's TEMP/TMP directory. Inspect the exact instance and page before CDP commands, retain its PID, and close only the instance created for the check.

PowerShell verification scripts should stop on errors and check native command exit codes. Distinguish a rejected action from dispatched input followed by an observation failure; preserve the original result before deciding whether another action is appropriate. A foreground query after activating a window cannot establish which window had focus before activation.

## Contributing

Start with the [contribution guide](../CONTRIBUTING.md) for issue and PR reporting, agent review and commit messages. Read the effective project instructions before changing source or tests. Keep changes scoped to their behavior and run the relevant registered checks. Use the current agreed branch, PR and merge policy for the intended delivery; the [version and delivery workflow](#version-updates-and-delivery) separates source synchronization from package publication. Product operation details belong in the [product documentation](product/operations.md), while version changes belong in [Release notes](https://github.com/Achbite/Achbit/releases).
