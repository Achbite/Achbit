# Debug interfaces and CLI reference

Use `achbit-debug` to control an isolated Debug build directly. Tool and UI actions need no model or Agent Loop. Use task commands only when the behavior under test involves Session, Provider or model review. A Debug package does not imply ordinary CLI/TUI, installer or release acceptance.

## Package and arguments

Build inside the project's Docker environment with `bash ./build.sh -debug --stage package-macos` or `--stage package-windows`. Packages are under `bin/debug/macos-arm64` and `bin/debug/win64`, without Setup/PKG or global command installation. Linux Debug builds are unsupported. The native macOS stage uses the existing build bridge.

Run the package's `./achbit-debug` on macOS or `.\achbit-debug.cmd` on Windows. Keep the package's relative paths intact. `launch --artifact` accepts the package directory (or the Debug `.app` on macOS), and checks its `BUILDINFO.json` for the Debug build kind. Rebuilding does not update running processes; restart the target GUI and Host before checking changed code.

| Argument | Meaning |
| --- | --- |
| `--state-root DIR` | Explicit isolated data root; overrides `ACHBIT_USER_ROOT`. Required for connected commands. |
| `--workspace DIR` | Existing directory for `launch` or `attach`; direct tools and Session operations use this scope. |
| `--control-id ID` | Override the local attachment receipt for an already attached controller. |
| `--params JSON` or `--params @FILE` | Structured parameters; an object is required. Explicit command options override matching fields. |
| `--input`, `--args`, `--command`, `--query`, `--plugin-selections`, `--recipe` | JSON or `@FILE`, parsed into structured values. |
| `--wait-ms`, `--event-sequence`, `--input-budget-tokens`, `--offset`, `--limit`, `--from-ms`, `--to-ms`, `--expected-pid` | Integer values. Other named options become strings; kebab-case becomes camelCase. |
| `--follow`, `--headless`, `--no-wait` | Flags interpreted by the relevant CLI command. |

Use `--params @request.json` for nested parameters or to avoid PowerShell JSON quoting. In PowerShell, set the root with `$env:ACHBIT_USER_ROOT = 'E:\debug-state'`. Debug state is separate from the ordinary application; launch does not copy credentials.

JSON results go to stdout. Errors go to stderr as JSON with a nonzero exit. The CLI retains failed result receipts on stdout where available. Observation streams and metrics export use JSONL. A timeout does not cancel a task or operation.

## Instance and GUI lifecycle

Run from the package directory; the test workspace must already exist:

```sh
./achbit-debug launch --artifact . --workspace /absolute/test-workspace --state-root /absolute/debug-state
export ACHBIT_USER_ROOT=/absolute/debug-state
./achbit-debug inspect
./achbit-debug gui ready
# At the end, close this launch's GUI and persistent Host:
./achbit-debug stop
```

| Command | Ownership and completion |
| --- | --- |
| `launch --artifact DIR --workspace DIR --state-root DIR [--headless]` | Creates a persistent Host and records ownership. Normal launch also creates a GUI and waits for the loaded workbench and connected Host; headless launch creates no GUI. Refuses an already running Host in that root. |
| `instances` / `inspect` | Inspect the selected state root, not all processes on the computer. With a live Host, both return its Debug snapshot. With no Host, `instances` returns `{"instances":[]}` and `inspect` fails. |
| `attach --workspace DIR` | Attaches to the discovered Debug Host. Does not acquire process ownership. Only one controller can be attached at a time. |
| `detach` | Releases the controller, direct-tool catalog and observation subscriptions. Active direct-tool operations must finish or be cancelled first. Session tasks continue. |
| `gui ready [--target main] [--gui-host-id ID]` | Reads GUI readiness, including document, bridge, Host connection and loaded component facts. A connected endpoint alone does not mean the workbench is ready. |
| `gui stop --expected-pid PID [--gui-host-id ID]` | Requests shutdown of the exact GUI, then waits up to 30 seconds for OS process exit. Success includes `exited:true`. Does not shut down a separately owned persistent Host. |
| `stop [--gui-host-id ID]` | Requires this receipt to own the current Host. Confirms the recorded GUI has exited before requesting Host shutdown; succeeds only on the matching Host's completed cleanup receipt. |

`surfaces list` publishes `guiPid` and `guiHostId` from the actual GUI process. Use those values for `gui stop`; `inspect.identity.pid` is the **Host** PID. If several GUIs are connected, select `--gui-host-id` from `inspect.guiHosts` for GUI commands. The local receipt is `<state-root>/data/agent-runtime/debug-controller.json`. Attaching to another instance does not carry over ownership; reattaching to the same launch retains it. Failed cleanup retains the receipt for diagnosis.

For a GUI started separately, attach to its state root, inspect surfaces, then close that exact GUI if authorized:

```sh
./achbit-debug attach --workspace /absolute/test-workspace
./achbit-debug surfaces list
./achbit-debug gui stop --expected-pid OBSERVED_GUI_PID --gui-host-id OBSERVED_GUI_HOST_ID
```

Use the normal Debug App startup followed by `attach` when validating GUI-owned Host lifecycle, including application updates. `launch` intentionally creates a persistent controller-owned Host, so it does not reproduce that ownership mode. Closing a GUI does not establish that every connected Host exited; check the appropriate owner. Do not close the ordinary product to validate Debug behavior.

## HTTP interface

Prefer the CLI for discovery, attachment receipts and lifecycle waits. The Debug Host also exposes these authenticated loopback interfaces:

| Endpoint | Request and response |
| --- | --- |
| `POST /api/debug/command` | `{"method":"tools.inspect","params":{"controlId":"ID","tool":"fs.read"}}`; returns the existing `{ok,data}` or `{ok:false,error,message}` envelope. CLI words map to dotted methods, such as `tools inspect` → `tools.inspect`; `action` remains `action`. |
| `POST /api/debug/observe` | `{"controlId":"ID","subscriptionId":"ID","follow":true,"waitMs":180000}`; returns `application/x-ndjson`, or the error envelope if the subscription cannot be opened. |
| `POST /api/host/shutdown` | Existing Host-shell lifecycle endpoint used by CLI `stop`, with `expectedIdentity`. Returns the same envelope with the Host shutdown receipt in `data`; `accepted` and `cleanupComplete` describe Host cleanup, not GUI exit. |

The two `/api/debug/*` routes are compiled only with `debug-control`. The Host connection comes from `<state-root>/data/agent-runtime/host-connection.json`; use its local address and the existing `x-achbit-host-shell-token` header. Do not include the token in diagnostics or example output.

`inspect`, `instances`, `attach`, and `gui.stop` do not require a controller ID. Other Debug commands use the active `controlId`. Raw `attach` also requires the discovered `instanceId`; raw `gui.stop` requires `expectedIdentity` and `expectedPid`. The CLI fills the current Host identity. The native `gui.stop` reply is only `{status:"accepted",pid,hostInstanceId}`: the CLI supplies the subsequent process-exit confirmation. Raw HTTP acceptance alone is not exit confirmation.

`launch` and `stop` are local CLI orchestration, not Debug RPC methods. `observe` uses the streaming endpoint. Internal `control.release` is invoked by `detach`, not exposed as a separate public command.

## Direct tools

```sh
./achbit-debug tools list
./achbit-debug tools inspect --tool fs.read
./achbit-debug tools call --tool fs.read --input '{"path":"one.txt"}'
./achbit-debug tools call --tool fs.read --input '{"path":"two.txt"}' --no-wait
./achbit-debug operation inspect --operation-id OPERATION_ID --wait-ms 180000
```

Each call is an independent Kernel operation with its own permissions and result. `fs.read` takes one file or bound directory; submit separate calls for concurrent reads. For a pending decision, use `operation respond --operation-id ID --decision-id ID --decision allow|deny` within existing authorization, or `operation cancel --operation-id ID`. Acceptance or approval is not completion. `tools call` waits up to 180000 ms by default; `--no-wait` returns the submission immediately. Explicit `operation inspect` defaults to a snapshot, with `--wait-ms` capped at 180000. `operation release --operation-id ID` requires a terminal operation and returns its existing record; it does not cancel execution or delete stored results. On Host restart, an unfinished direct Debug operation becomes `indeterminate` with its previous status and attempt identity. Its last resource-release evidence is preserved.

Optional plugins: `components list`, `components inspect --uri URI`, then `components activate --plugin-selections JSON` using the inspected catalog. `components list`/`inspect` show installed registrations. In a direct tool context, `plugin.search` and activation also use the control's bound `--workspace` to discover project Skills. This checks the Kernel tool, not a Session run. Activation does not grant execution permission. Direct tool contexts currently lack the run-owned browser/desktop bindings; activating Computer Use alone does not make those tools callable. Use the GUI actions below when suitable. Report an unavailable path rather than starting a fixture Provider or Agent merely to manufacture GUI state.

## GUI actions

```sh
./achbit-debug surfaces list
./achbit-debug surfaces inspect --target main
./achbit-debug surfaces actions --target main
./achbit-debug action --target main --name ui.action --observation state --args '{"actionId":"composer.controls.attachments","waitFor":{"actionId":"composer.controls.attachments","attribute":"aria-expanded","equals":"true"}}'
./achbit-debug action --target main --name click --args '{"selector":"OBSERVED_SELECTOR"}'
./achbit-debug action --target main --name plugin.action --args '{"componentId":"OBSERVED_ID","action":"OBSERVED_ACTION","arguments":[]}'
```

Use current surface IDs, selectors, component signatures and availability from inspection. Component observations include stable `ownerId`, document/instance identity, source locations and declared DOM boundaries. An inherited region identifies its container, not complete coverage of all child controls. Plugin descendants without their own declarations report `implementationCoverage: plugin-internal-unmapped` and the current renderer ID/generation. Repeated owners keep distinct instances; ambiguous selectors/instance IDs are rejected instead of choosing the first match. Unmounted or unmarked boundaries remain explicit.

Opening the Debug app automatically enables ownership labels for the current document. Hover or focus a control to see its owner, part, instance and source. Controls with a declared `actionId` also display that exact CLI action ID. Use `action --target main --name ui.overlay --args '{"enabled":false}'` to turn labels off in that document, or pass `true` to turn them back on. Its label is positioned within the viewport independently of the highlighted control's width, including narrow icons and dividers. It never intercepts business clicks or changes layout. Multiple source declarations are reported as ambiguous. Source locations come from build-time declarations in a Debug-only resource. Ordinary and Debug packages load the same business GUI assets, with diagnostic code attached only by Debug packaging.

`surfaces actions` lists currently mounted, explicitly declared interactions. A stable `actionId` identifies the operation; `target` identifies the existing Session, activity, question, option, or file. Copy target fields from the current catalog. Omitting fields is allowed only when the match is unique. Duplicate, unmounted, unavailable and undeclared-availability targets fail without invoking a handler. For example, a mounted tool card exposes `conversation.tool.toggle` with its `sessionId` and `activityId`. Virtualized cards must first be mounted through normal navigation/scrolling.

Repeated controls share an action ID and identify their mounted target with session, project, row, round, interaction or artifact IDs. The three new-chat entries use `navigation.sidebar.new-chat` and distinguish the primary, project and standalone buttons with `target.entry`. Use the current catalog for the primary button’s project context. A sidebar button revealed by keyboard focus may report `debug_element_pointer_inactive`. Bring the Debug window to the foreground with `window.focus`, focus its catalog selector, and check availability again before invoking the action ID. The click still checks the actual hit target.

Rich-text actions use `conversation.table.expand` / `close`, `conversation.table.save` / `save-expanded`, `conversation.code.copy` / `save`, `conversation.math.save`, `conversation.diagram.save` (PNG) / `download` (SVG), and `conversation.preview.toggle-source` / `reload` / `open-reader` / `save`. Image saving is a presentation/Host operation and preserves the current content and preview state. Message content carries the canonical `sessionId` and `rowKey` (the existing stream ID for provider text), plus `contentKey`, the parsed Markdown `blockKey`, and the nested node's source `nodeOffset`. Identical text at different positions therefore has different targets. These semantic targets survive virtual row remounts and completion of the same stream; React instance IDs and generated selectors are only valid for the current mount. Navigate or scroll normally until a target mounts, then reuse its action ID and target. Content edits can change parsed source positions; discover the new targets after an edit. Unscoped Markdown does not claim a durable block target.

Message attachment actions use `conversation.references.open` with the original `messageId` and `referenceId`. Preview actions also identify `artifactId` and `location` (`inline` or `reader`); repeated inline references retain their own block positions. They operate the existing controls and do not change the preview retention policy. Table dialogs expose their matching `close` action. Source-view code copying remains a separate code action with `contentKey: "preview-source"`.

The catalog and receipt distinguish `dom.click`/`dom.type`/`dom.select` from `component.callback`. DOM declarations point to the real rendered control and reuse its ordinary handlers, disabled state and hit checks; these are synthetic DOM events (`trustedNativeInput: false`), not OS input. Existing region callbacks retain their own completion contract. `unmarkedVisibleControls` explicitly lists remaining controls without semantic action declarations; catalog coverage is `declared-interactions-only`, never a claim to cover all UI. Native windows, menus and dialogs retain the separate observed IDs and commands below.

Stable action waits accept `actionId`, `target` and an expected `attribute`/`equals`, `value`, `text`, `visible` or `absent` condition. Component-state waits accept `ownerId`, `target`, `path` and `equals`. A timeout preserves the executed action and reports incomplete observation. A successful DOM condition does not assert Session task completion, persistence or authorization. Batch pipelines should specify each scenario's preconditions and result assertions; never blindly replay toggles or approve every decision to make a test pass.

DOM actions: `click`, `type`, `select`, `key`, `scroll`, `focus`, `wait`. A component callback returning does not establish asynchronous business completion.

Add `waitFor` to `--args` to observe a result, with `timeoutMs` up to 15000:

```json
{"selector":"OBSERVED_SELECTOR","waitFor":{"selector":"RESULT_SELECTOR","visible":true,"text":"Expected text","timeoutMs":15000}}
```

Conditions also support `value` / `absent`, or `{"componentId":"ID","path":["data","activeSessionId"],"equals":"SESSION_ID"}`. A UI condition is not a task terminal state. Clicks check the real hit target; keyboard dispatch does not guarantee native editing defaults.

On Windows, a top-level WebView2 navigation can replace the document before a click or key observation returns. When the native URL changed and the action bridge failed, the receipt is `partial` (nonzero exit), with the original error and both URLs in `observationFailures`. Inspect the new surface before deciding whether any further action is needed. The URL change alone does not prove the input caused it.

Native selectors use `surfaces inspect --target native-dialog`, then `action --target native-dialog` with observed `dialogId` and node paths:

| Action name | Arguments |
| --- | --- |
| `dialog.inspect` | `nodePath` for an observed subtree |
| `dialog.press` | `nodePath`, optional published `action` |
| `dialog.setValue` | `nodePath`, `value` |
| `dialog.selectRow` | `nodePath`; macOS collection selection also uses `collectionPath` |
| `dialog.cancel` | Current `dialogId` |

For a native menu, use `action --target main --name menu.select` with the `itemPath` returned by `surfaces list`. macOS dispatches the native action on the main queue after the Debug callback returns, so menu Quit can enter the normal application exit path without locking the callback. An action that closes its own GUI may lose the subsequent observation or connection; use `gui stop` when the goal is confirmed process shutdown.

Window actions use `window.focus`, `window.minimize`, `window.show`, `window.hide`, `window.maximize`, `window.unmaximize`, or `window.close`. `window.close` is a window action; use the lifecycle commands above for process cleanup.

File/directory pickers use the ordinary Tauri path in both builds; the mixed path picker uses the same modal/thread implementation in both. Diagnostics never substitute a sheet or worker merely to make inspection possible. Native inspection is limited to dialogs actually registered by the shared adapter; Tauri-owned dialogs or modal loops that do not serve the Debug bridge may require manual observation. Do not interpret an unavailable observer as a cancelled or completed selection.

Use published AX/UIA actions when available; the original `nativeDialogs.lastResult` confirms selection or cancellation for registered dialogs. System permission and external login windows require human handling.

Receipts retain before/after observations, errors, operation identity and timings. The default `--observation full` also captures `screenshot.contentRef` and native dialog state; missing capture or truncated observation returns `partial` and a nonzero CLI exit. The explicit `--observation state` mode omits those two captures and reports `not-requested`, while retaining DOM/component observations, frame timing and wait conditions. It proves no visual or native-dialog result and does not silently replace a failed full capture. Inspect the receipt; do not replay an action just to obtain a screenshot. Load the original capture through an available image reader when visual evidence is needed; a path, archive or presentation alone does not load pixels.

`frame-not-observed` means the WebView did not deliver the two animation-frame callbacks within the observation deadline; it does not undo the dispatched action. A fully covered or hidden window can retain readable DOM state while its WebView pauses animation frames. The frame check schedules a one-second timeout. The first hidden state changes that timer to 2.5 seconds from the original start, allowing two fresh frames after visibility returns. Subsequent visibility changes do not reset the timer. A suspended WebView may deliver the timer itself late. The check never raises the window. On timeout, inspect `timing.visibilityState` and `timing.coveredDuringObservation` alongside the original error. For a window hidden by Debug control, restore it with `window.show` and `window.focus`, then use `wait` or inspection to check the already changed state instead of replaying the click. State-only observation still requires frames and must remain partial when they are unavailable. A later successful observation does not retroactively change the original receipt or identify an unrecorded historical cause.

## Session tasks and results

```sh
./achbit-debug task submit --text 'Read one.txt and report its contents' --follow
# Or follow future events of an existing task:
./achbit-debug observe subscribe --session-id SESSION_ID
./achbit-debug observe --subscription-id SUBSCRIPTION_ID --follow --wait-ms 180000
./achbit-debug task inspect --session-id SESSION_ID
./achbit-debug observe status --subscription-id SUBSCRIPTION_ID
```

`task submit` subscribes before execution. One `--follow` connection delivers grouped text/tool facts, decisions and terminal state. Quiet timeouts do not cancel work; keep that connection instead of repeatedly polling or analyzing each stream fragment. An existing-task subscription covers future events, not history. Read the task's own terminal result; a closed stream is not success. Without `--follow`, `observe` returns one frame; with it, quiet wait timeouts emit a status frame and continue on the same connection. Disconnecting a follow stream releases that subscription, not the task. `observe status` is a diagnostic snapshot of an existing subscription, not a replacement for pushed events.

To select plugins, read `components list` and supply `pluginSelections` in `task submit --params @request.json --follow`. Each selection contains `selectionId`, `uri` and `label`. The Host resolves selected URIs from its current catalog and reports unavailable or disabled plugins. The catalog revision remains part of the observed runtime snapshot; callers do not forward it with selections.

| Need | Command |
| --- | --- |
| Follow-up input | `task message --session-id ID --text TEXT` |
| Answer an existing decision | `task respond --session-id ID --command JSON` using its actual schema |
| Cancel a task | `task cancel --session-id ID --run-id ID` |
| Original operation result | `result read --operation-id ID` |
| Original tool record | `result read --record-id ID` |
| Original Session event | `result read --session-id ID --event-sequence N` |

Forwarded child decisions retain `sourceSessionId` and `agentRoute`; respond using the child's identity. A newly created root conversation copies the current subagent defaults. Use `session.subagent-settings.set` with the complete `settings` object to update an existing root conversation. Its projection’s `subagentSettings` is the saved selection; its running task keeps its original runtime snapshot. Saving does not start a model request or change another conversation. Session work mode uses `task respond --session-id ID --command '{"type":"session.mode.set","mode":"minimal"}'` (or `"full"`). `task inspect` reports the saved `projection.mode` and the current `projection.run.mode` separately. The selection applies to the next run; it does not cancel the current task or change model, permissions, sandbox or history. GUI/CLI/TUI `/SimLoop` and `/FullLoop` shortcuts ignore command-name case and submit this same command.

### Deliver observations to another Session

Delivery is off by default. Attach two separate local Debug Hosts and choose an existing root Session in each attached workspace. Use the source's `inspect` and `attach` receipts. Run the following commands on the receiver. A binding can send future public text and streamed tool output to the **receiver's configured Provider**, which may incur charges. Use a test Provider and disposable workspaces for verification.

```sh
./achbit-debug observe bind --session-id TARGET --source-root /absolute/source-state \
  --source-instance-id INSTANCE --source-control-id CONTROL --source-session-id SOURCE \
  --source-run-id RUN --input-budget-tokens 4096
./achbit-debug observe binding --session-id TARGET --binding-id BINDING
./achbit-debug observe unbind --session-id TARGET --binding-id BINDING
```

Choose an active source run or omit `--source-run-id` to observe the Session through the next run settlement. The source Host checks its own attachment and workspace. The receiver checks the selected instance and target workspace. Keep the returned `bindingId`. Only one live binding for this source instance, source Session and target Session is allowed. No model tool can create a binding.

The Host opens a dedicated follow subscription with `observe.subscribeResults`. Both ends require explicit support for public results. The source excludes internal turns, child decisions and results from runs that have received observation mail. This prevents reciprocal bindings from waking one another repeatedly. The collaboration bus assigns each delivery the binding ID and observation sequence. Session records untrusted `debug.observation` mail and owns the single Agent Loop. An idle Session can wake with tools and web search disabled. A running Session can accept one unread delivery at a time under its existing permissions. Further delivery waits for Session changes. The bus can hold up to 32 more batches during this wait. Overflow interrupts the binding at the last confirmed position. Heartbeats, wait timeouts, decision prompts, references alone and empty batches cannot start inference or answer a decision.

The default per-delivery limit is 4096 estimated tokens. Choose 512 through 32768. The receiver caps the limit against measured context when available and reserves space for the source identity and escaping. The source uses smaller batches. Text offsets count UTF-16 code units and tool stream offsets count bytes. Inspect `sourceInstanceId`, `sourceSessionId`, `subscriptionId`, sequence and item ranges together when reassembling output.

`lastAcknowledgedSequence` covers consecutive processed frames including metadata. `deliveries` counts frames accepted by Session and `lastRunId` identifies the latest receiving run. A receipt confirms journal admission. Check the run separately for completion. A gap, disconnect or receiver restart leaves an interrupted binding with a `missingRange` after the last confirmed sequence. An unknown end remains `unknown`. Check both journals before creating a new binding. There is no automatic reconnect, replay or cancellation of the source operation. Unbinding or detaching releases the route and leaves admitted work intact.

For a local source-tree regression, build the CLI and daemon with their `debug-control` features, the first-party binaries and the shared userspace packages. Run `python3 -I -S -B scripts/tests/debug-observation-binding.py` in the development container. It starts two isolated Hosts and local test Providers.

## Measurements

```sh
./achbit-debug metrics query --kind tool --tool fs.read --group-by tool,status
./achbit-debug metrics query --kind ui --event click
./achbit-debug metrics query --kind component --group-by component,event
./achbit-debug metrics query --kind session --session-id SESSION_ID
./achbit-debug metrics query --kind provider --session-id SESSION_ID
./achbit-debug metrics export --kind tool > tool-metrics.jsonl
```

| Kind | Source |
| --- | --- |
| `tool` (default) | Independent Kernel tool operations and timing. |
| `component`, `ui`, `event` | GUI component/action measurements; these names route to the same GUI measurement interface. |
| `session`, `run` | Session timing for `sessionId`, optionally `runId`. |
| `provider` | Provider request measurements and usage. |
| `usage` | Existing usage query API; supply its structured query through `--query` or `--params`. |

Normal composer, reading and settings help interactions in a Debug window can publish semantic observations. Run `metrics query --kind component --event send.receipt` or select the event in a UI query. Look under `samples[].observation` for the originating identities and facts. Each sample's operation ID identifies the receipt that collected it. Join `send.input` to `send.command` by submission ID, then to `send.feedback-dom`, `send.receipt` and `send.projection` by command ID and originating Session. A `send.feedback-dom` sample with phase `local` describes the ordinary draft mounted in the transcript, not acceptance; before Session creation join it by submission/command ID. A committed user row carries the command identity from the matching `input.accepted` fact. Use `metrics query --kind session --session-id SESSION_ID --command-id COMMAND_ID` to obtain the stored command status and the exact `input.queued`, `input.accepted` and user `message.committed` event identities that exist. Match their `messageId` and committed sequence to `reading.latest-user-dom`. A missing command, a rejection and a queued input awaiting a commit have distinct coverage. This targeted read returns identity fields without fetching the complete Session projection. DOM presence, geometric intersection and document visibility each describe a different condition. Confirm actual foreground presentation through the platform when needed.

A `reading.jump` identifies a clicked row. At rest, `reading.viewport` reports the first reading anchor, its offset, distance to the end and the indices of the selected and visible navigation ticks (zero-based). A wheel batch reports the number of delivered and trusted wheel events. A scroll without observed wheel input has no inferred input cause. Settings help emits `help.opened` and `help.closed` with the owning instance, source and reason. These records omit message contents, typed text and credentials.

On macOS, the Debug workbench marks a GUI metrics request as user-initiated while collecting and returning its results. This lets the operator query a hidden workbench without keeping the computer awake between requests. The same receipt scan, filters and export apply whether the window is visible or hidden.

Each WebView keeps its latest 4096 component measurements until a UI action collects them or a GUI metrics query drains them into a native receipt. Merely inspecting a surface or listing actions does not drain this buffer. Overflow evicts the oldest samples and is reported through `components.dropped`, `incomplete` coverage and the metrics query’s `droppedComponentMeasurements`. The samples collected with a click can predate it. A partial receipt still contains the observed UI outcome; inspect that outcome before deciding whether to repeat an operation. For bounded batches, collect component metrics between batches and check the loss counter.

`metrics export` writes each available record as a JSONL line and finishes with a `metrics.summary` line containing the remaining metadata. Use `--params JSON` or `@FILE` for filters; `fromMs` / `toMs` are epoch milliseconds. Kernel timing uses `Us`; UI/component timing uses `Ms`. Preserve coverage and unknown values; do not sum overlapping spans or mix Session-only and child-inclusive usage. External controller tokens are not measured by the target.

Stop when the requested behavior has sufficient evidence. Direct actions, fixtures, real-model tasks and native visual checks prove different things; they are not a checklist to run every time.
