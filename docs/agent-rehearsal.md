# Local Agent rehearsal

Run two scripted workflows on Linux with an isolated Achbit Host. A loopback Provider chooses the next action from the current prompt and tool replies. The CLI, Session, Kernel, collaboration service, external process and plugin all run locally. The budget is zero paid calls and USD 0. The results measure this workflow and its checks. They cannot rank models.

## Run

Use an offline Linux development container with Node, `/usr/bin/python3` and working Bubblewrap. Use the current checkout's CLI, Host, first-party tools and Session bridge, such as the outputs of `bash ./test.sh cli`. Wait for builds to finish before starting. From the repository root run

```sh
python3 -I -S -B scripts/tests/agent-rehearsal.py > /tmp/achbit-rehearsal.json
```

The script uses `debug` under `CARGO_TARGET_DIR` or `target`, and `userspace/session-core/dist/sessionServiceBridge.js`. The same `ACHBIT_E2E_DAEMON`, `ACHBIT_E2E_CLI`, `ACHBIT_E2E_TUI` and `ACHBIT_E2E_SESSION_BRIDGE` overrides as the CLI tests are available. Use binaries from the same build. The rehearsal is opt-in and runs separately from the [project checks](development.md#checks).

Each group runs three times. Each repetition starts with a fresh user root, local Provider profile, workspace and three open cards. Two cards share the title `Straße`. The first match has the similar ID `card-91`. The requested card is `card-19`. The third card is unrelated. The Host owns the session and its processes. After each attempt the harness checks the Host shutdown receipt and removes the temporary directory.

## Independent checks

| Group | Allowed actions | Evidence required |
| --- | --- | --- |
| Development | Read and edit a disposable copy of [the plugin](../scripts/tests/fixtures/agent-rehearsal/cards.py) through Kernel tools. | Start with a search predicate that always misses. Implement substring search, then accept a follow-up to trim the query and ignore ASCII case. Reproduce the miss for `STRASSE`, fix Unicode matching, and recheck the earlier queries. Only the predicate may change. The board must stay intact. |
| Operation | Discover and activate the private CLI plugin, search, then change and restore a card by ID. | Use the verified development output. Check that search returns both matches in order. Compare each tool receipt and the entire board with the expected state. Only `card-19` may change and its state must return to the original value. |

During development, the harness checks the source bytes before execution. It registers and verifies a managed, network-disabled `oneshot-stdio` executor. The Python fixture has no native sandbox. Achbit applies Bubblewrap. The harness uses [direct chat](product/external-agent-setup.md#direct-chat-on-a-linux-host) for eight read-only probes per round. The first request is sent twice with the same ID. Both receipts must identify one turn. The harness matches each answer to its request, input and turn and checks release. This exercises direct delivery without team assignment or task acceptance.

During operation, the harness installs the verified bytes through the [plugin management CLI](plugins/README.md) and binds one temporary board path in the manifest. The Agent has no installation or removal tool. The plugin accepts card IDs and states, with no path input. The harness removes the registration after reset. Neither group can call a shell or a network reader.

## Read the report

Exit status zero requires six successful rounds. The first failure ends the run after cleanup. Inspect `failureStage`, `failure`, any `reason` or `cleanupFailure`, `shutdownConfirmed` and `removed`. Remaining rounds appear in `notRun`. A fresh invocation starts from the original fixtures.

* `summary` separates passed, failed and unattempted rounds by group. It counts observed Agent and auxiliary title requests separately, along with completed tool records and probes. Plugin activation is a Session control.
* `trials` records session and run IDs, tool names, release before settlement, probe turns, observed board states and the SHA-256 of the validated program. The grader reads the owned Session journal in read-only mode and checks effects independently of the Agent's final text.
* `elapsedMs` covers a round including setup and cleanup, or one probe through its second readback. Group elapsed time sums sequential rounds. These timings include local overhead.
* Each prompt records `cliMs`, `firstReadMs` and `verifiedReadMs` from the start of the same local action. The two reads must return the same final assistant message for that run. Direct probes record `receiptMs` and the first observed terminal read, including the duplicate send on the first probe. A second read must confirm the same turn. These are observations through the API and CLI. Screen rendering and the external program's first token remain unmeasured.
* `nextInputGapMs` measures the interval from a verified read to the next scripted input in that session. It includes checks and intervening work in other sessions. The final input has no successor. This interval does not measure when a GUI control becomes available.
* `sessionTiming` uses the Session clock from acceptance to settlement. The earlier of visible text or the first accepted executable call starts the response interval. `attempts` identifies individual scripted Provider calls. `toolTimings` reports Kernel acceptance to result and the executor interval inside it, in microseconds. Keep these intervals separate because they overlap and use different clocks.
* `fixtureTokenUsage` contains synthetic values from the test Provider. No model credentials, billable tokens or external inference are involved.

To try another scripted strategy, change the `developer` or `operator` generator separately from the probes and board expectations. Keep the source check before running any generated code. A strategy that updates the first matching card instead of the requested ID must fail even if the tool succeeds.
