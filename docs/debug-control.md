# Achbit Debug CLI quick reference

Debug provides isolated, targeted validation. Tool and UI operations call interfaces directly without a model or Agent Loop. Start a task only when validating Session, Provider, or model approval behavior. A Debug build does not establish acceptance of standard installers, CLI/TUI packages, or a release.

## Launch

Use the project's Docker build entrypoint: `bash ./build.sh -debug --stage package-macos`, or `--stage package-windows` for Windows. Outputs are in `bin/debug/macos-arm64` and `bin/debug/win64`. Debug builds do not produce Setup or PKG installers and are not supported on Linux.

Run from the artifact directory with an existing test workspace:

```sh
./achbit-debug launch --artifact . --workspace /absolute/test-workspace --state-root /absolute/debug-state
export ACHBIT_USER_ROOT=/absolute/debug-state
./achbit-debug inspect
```

On Windows, use `.\achbit-debug.cmd` and set `$env:ACHBIT_USER_ROOT = 'E:\debug-state'` in PowerShell. Each connection command requires an explicit state directory. Do not reuse standard application data or copy its credentials by default.

On macOS, a GUI launched by `achbit-debug launch` uses the selected state root for its WebKit storage. Reuse the same root to check a restart. Previously shared WebKit data stays in place and is not imported. The Host keeps its normal shell environment.

## Isolated macOS preview checks

For a local CLI preview trial, stage a signed Debug app and fresh state together in a private directory under `/private/tmp`. The test helper `scripts/tests/macos_preview_sandbox.py` returns a command prefix from `preview_sandbox(app, state)`. Apply it to **both** the staged kernel and the CLI. It checks an allowed command and a denied executable before starting the trial. The kernel's managed Shell inherits the restriction. Keep the working directory, HOME, and temporary files in the trial directory.

Check the delivery event and the final inline reference separately. Test the delivered HTML in the GUI fixture inside the development container. Record which checks ran and which processes started. This fixture restriction leaves ordinary Shell permissions unchanged.

## Check desktop pet resizing on macOS

In the isolated GUI, open **Settings → Appearance** and select an octopus. Start at 100%, drag the size slider to 200%, then to 75% and back to 200%. Use **Reset to 100%** and repeat after reopening the GUI at 200%.

Observe the floating panel itself. A correct DOM rectangle can still leave the artwork clipped. Check the head, feet and sleep marks at both ends of the slider. At 200%, the panel should measure 136 × 122 points. Click the head to see the heart. Right-click near the head, dismiss the menu with Escape and drag the body immediately. The menu should open at the click and the first drag should keep the grabbed point under the pointer.

## Internal macOS and Windows Git fetch experiment

`python3 scripts/tests/git-fetch-debug.py <native-debug-package>` starts an isolated headless Debug Host, a disposable repository and an anonymous loopback HTTPS upload-pack service. Use `bin/debug/macos-arm64` on Apple Silicon or the local win64 Debug package on Windows. The Windows fixture uses the system-wide Git for Windows installation and its OpenSSL executable. The verifier requires a Git version that supports `git fsck --no-references` (Git 2.50 or later). The operation is available only through the attached Debug controller.

The fixture registers one port and a base64 DER trust anchor in the new Host's startup environment (`ACHBIT_DEBUG_GIT_FIXTURE_PORT`, `ACHBIT_DEBUG_GIT_FIXTURE_CERT`). Neither can be supplied by the caller. Only `https://127.0.0.1:<port>/fixture.git`, the already configured `origin`, and one lowercase ASCII branch component are accepted. Every call needs a new decision. A network denial, Plan-only mutation policy or unsupported file scope cannot be overridden by this decision.

```sh
# In the fixture's already-attached Debug control (not a production repository):
./achbit-debug git fetch --input '{"remote":"origin","branch":"main"}'
./achbit-debug operation respond --operation-id ID --decision-id DECISION --decision allow
./achbit-debug operation inspect --operation-id ID --wait-ms 30000
```

On macOS a Seatbelt worker performs the TLS discovery GET and `git-upload-pack` POST. An offline Apple Command Line Tools Git verifies the bounded pack. A separate Seatbelt worker installs the named pack and index and publishes one loose tracking reference.

On Windows the Debug Kernel performs the two HTTPS requests directly against the registered IP, port, path and trust anchor. It disables proxy discovery, redirects and retries. A separate offline LPAC runs the fixed Git for Windows verifier against private staging. After verification the Kernel installs the pack and index and publishes the approved reference through handles bound to the repository. The fixture checks creation, fast-forward, denial, stale approval, cancellation during download, certificate and redirect rejection, competing writers and cleanup. Its in-publication cancellation test uses a macOS-specific worker.

Each platform reports `output.pack`, `output.packIndex`, `output.refUpdate` and `output.cleanup` independently. On Windows a failed removal of the writer’s temporary object or ref lock also sets `output.writerCleanup` with the step, filename and error code. The original write outcome stays available. A conflicting lock or old OID ends the operation. Cancellation or a lock conflict after object installation can leave unreferenced objects. Inspect the recorded reference observation when a writer outcome is uncertain.

Prototype limits: SHA-1 files backend, pre-existing `refs/remotes/origin/`, explicitly disabled remote reflog creation, no existing target reflog, no packed refs, shared/linked worktree, shallow/partial clone, custom hooks/config, alternates, submodule recursion, tags, or force updates. On macOS the staging and project object directories must share a volume for atomic no-replace installation. On Windows staging stays under the local user temporary directory and the approved repository may be on a different fixed local volume. The writer copies the verified bytes into the project object directory, then atomically renames that file within the directory. Four pending/active fetches maximum; 8 MiB per pack, 8,192 objects and 64 MiB verified logical size. **Do not reconfigure a real repository to make it pass these gates.** Public origins and default clone layouts are not accepted by this experiment.

For Windows cross-volume acceptance, supply an existing writable directory outside any repository on a different fixed local volume. The fixture creates and removes its own temporary project there. Host state and verifier staging stay under the usual temporary directory. A successful cross-volume receipt reports `stagingAndProjectOnDifferentVolumes: true`.

```powershell
python scripts/tests/git-fetch-debug.py bin/debug/win64 --cross-volume-parent E:\Temp
```

## Live input while a reply is streaming

Run `python3 scripts/tests/live-input-debug.py --artifact bin/debug/macos-arm64 --work-root NEW_DIR` on Apple Silicon, or use `python` and `bin/debug/win64` on Windows. The work root must be new. With an isolated Debug workbench and a loopback Provider, the script sends a follow-up while streaming and answers two pending question cards in reverse order. It checks the originating run, the stored option IDs, the labels and response-language instruction in the next Provider request, and that no answer is duplicated. GUI actions use synthetic DOM input, not OS keystrokes.

## Plugin repair and registration identity on Windows

From the checkout in PowerShell, point the existing CLI regression at the **same** Debug runtime for every component:

```powershell
$pkg = (Resolve-Path .\bin\debug\win64).Path
$env:ACHBIT_RUNTIME_DIR = $pkg
$env:ACHBIT_E2E_DAEMON = "$pkg\achbit-kernel.exe"
$env:ACHBIT_E2E_CLI = "$pkg\achbit-cli.exe"
$env:ACHBIT_E2E_TUI = "$pkg\achbit-tui.exe"
$env:ACHBIT_E2E_NODE = "$pkg\node\bin\node.exe"
$env:ACHBIT_E2E_SESSION_BRIDGE = "$pkg\session-core\dist\debug\sessionServiceBridge.js"
python -X utf8 -I -S scripts/tests/plugin-repair-cli.py
```

The fixture starts its own Host and loopback Provider in a temporary directory. It verifies service rollback, ZIP repair, current and legacy Skill selections, and same-name CLI/MCP routing. It does not contact a live model or restart an existing Host.

## macOS WebView capture regression

Run `python3 scripts/tests/macos-webview-capture-debug.py --artifact bin/debug/macos-arm64 --work-root NEW_DIR` with a fresh directory on an interactive desktop. Keep the test window visible and at a fixed size. The script checks PNG dimensions and samples GUI resident memory over 24 full observations after four warm-up captures. It flags sustained growth of at least half an uncompressed frame per capture. The measurement covers the GUI process alone. No model request is needed.

## Packaged Provider-stage checks

After building, run the existing fixture script on the target host from the checkout:

```sh
node scripts/tests/provider-stages-debug.mjs \
  --artifact "$PWD/bin/debug/macos-arm64" \
  --work-root "$PWD/.task-artifacts/provider-stages-run-001"
```

The work-root parent must exist and the run directory must be new. On Windows, use absolute paths for `bin/debug/win64` and a new work-root. Pass the package directory containing `Achbit-Debug.app` on macOS; the script resolves its `Contents/Resources` and `Contents/MacOS` paths. Windows uses the flat package directory.

The eight scenarios cover ordinary work, model handoff, manual Plan confirmation, compaction, disabled hosted search, handoff input budgets, HTTP 503, and an incomplete response caused by `max_output_tokens`. The last two assert the packaged shared classifier, retain the original error, and require one request with no automatic retry. `report.json` records the package identity, cases and request counts. These checks use a loopback Responses fixture through the packaged Host/Session/Kernel, stop their owned Debug instance, and do not establish real-Provider or GUI rendering acceptance.

## Startup timing

To investigate startup latency, set `ACHBIT_STARTUP_TIMING=1` for the target process. The GUI and its Host emit `[startup-timing]` records to stderr with stage, PID, wall-clock microseconds, and elapsed process time. This is disabled by default and excludes connection tokens and user content. GUI records are in its stderr; Host records are in the instance's startup diagnostics directory, in `daemon.stderr.log`.

`gui.window_begin` to `gui.index_begin` covers native WebView creation and first navigation. `gui.index_begin` to `gui.index_end` covers only resolving and reading the entry HTML. Inspect WebView modules, requests, and visible controls separately; finishing resource reads does not establish that the first screen is usable.

Compare the external launch timestamp with `gui.entry` to identify waiting before entry, then compare `gui.daemon_start`, `kernel.entry`, `kernel.published`, `gui.daemon_ready`, and `gui.proxy_ready`. `kernel.execution_finished` marks the end of initialization; readiness and health results determine success. Intervals across threads and processes can overlap and must not simply be added. Record first artifact launch, repeated launch at the same path, and a cold launch after clearing system caches as separate observations.

## Commands and lifecycle

The [Debug interfaces and CLI reference](product/debug-control.md) is the canonical command inventory, including arguments, HTTP envelopes, direct tools, GUI actions, Session observation and metrics. It is also shipped under `productDocsPath` for shell-based discovery inside Achbit. `./achbit-debug --help` lists the implemented CLI command groups.

| Need | Entry point |
| --- | --- |
| Run one tool without a model | `tools list`, `tools inspect`, `tools call`, then `operation inspect/respond/cancel/release` |
| Inspect or operate GUI/components | `gui ready`, `surfaces list/inspect/actions`, `action`, `components list/inspect/activate` |
| Run an Agent task | `task submit --follow`; `task inspect/message/respond/cancel` |
| Observe an existing task | `observe subscribe`, then one `observe --follow` connection; `observe status` for diagnosis |
| Read facts and timings | `result read`, `metrics query/export` |
| Close an owned launch | `stop`: GUI exit followed by persistent Host cleanup |
| Close a separately started GUI | `gui stop --expected-pid PID [--gui-host-id ID]`, using values from `surfaces list` |
| Release control while retaining tasks | `detach`, after active direct-tool operations finish |

`launch` creates a persistent controller-owned Host; `attach` does not acquire ownership. For update and GUI-owned Host lifecycle checks, start the normal Debug App and attach to that instance instead. `gui stop` confirms GUI process exit; it does not stop a persistent Host. `inspect.identity.pid` identifies the Host, while `surfaces list.guiPid` identifies the GUI. `instances` inspects only the explicitly selected state root. A test harness that keeps the GUI as its own child must reap it concurrently with the CLI shutdown wait; a terminated but unreaped child can still appear present to another process.

UI actions preserve dispatch versus observation: `partial` remains nonzero, and a menu/window action that closes its own surface may interrupt observation. Use `gui stop` for confirmed shutdown. Read actual selectors and action signatures first; do not replay a completed action merely to obtain another screenshot. Direct tools, GUI actions and observations do not start model requests. Direct tool context does not supply Session/run-owned browser or desktop bindings; see the shipped reference for the supported paths.

Building does not update running processes. Restart only the target GUI/Host within the authorized scope and keep the standard installation independent.
