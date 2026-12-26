# Set up an external Agent for Achbit

When a user says “帮我配置 Codex CLI”, “帮我接入这个本地 Agent 仓库” or “set up an external agent”, follow the steps below on the Host that runs the executor. A new installation lists Achbit as its bundled executor. External recommendations help choose a setup path. The program comes from the user's installation, their source checkout or the publisher.

## Settings and collaboration from a conversation

First read the installed [operations guide](operations.md) using the built-in file reader. The **Achbit product resources** on the result identify this run's `achbitCli` and `hostDataDirectory`. Use both paths on every call, even for readback. Run on that Host with `requestHostPermission` and the reason. Use the following commands after `"<achbitCli>" --host-data-dir "<hostDataDirectory>"`. Use `--help` for the command index. No Achbit source, storage edits, private routes or UI automation are needed. If administration is unavailable, report the missing access.

| User intent | Operation and scope |
| --- | --- |
| Add temporary members here | Use the coordinator's `projectMembers`, `projectCreateMember` and contact controls when enabled. A conversation-private executor cannot be used in a shared template. |
| Settings → Agent management → Executors | `executors list`, `executors register --input -`, `executors verify ID`. Find existing programs first. Follow the registration steps below. |
| Talk directly to a registered program | Use [direct chat](#direct-chat-on-a-linux-host) on a supported Linux Host. Select an external registration separately from Achbit model profiles. |
| Settings → Agent management → Templates | `templates list`, then `templates save --input -` once per reusable template. For three independent role templates save three single-member definitions. |
| Collaboration settings for one conversation | `collaboration show --input -` with `{"projectId":"PROJECT","scopeSessionId":"SESSION"}`. Use the actual parent conversation and project. For independent chats use the session ID for both. |

For a request limited to Settings, stop after readback. Do not apply a template, change the default team, dispatch work, sign in or enable autonomous configuration without a separate request. Existing conversation members retain their bindings.

### Direct chat on a Linux Host

Direct chat runs the selected external program without an Achbit model, coordinator, team assignment or acceptance task. The initial release supports an enabled, verified, managed `custom` registration using `oneshot-stdio` with networking disabled. Check `executors list` for the registration ID and current probe result. Choose a project with a workspace directory. For an existing project conversation, `sessions --json` shows its `projectId`.

Before creating the chat, confirm that the program has no native sandbox. This describes the program's own isolation. Achbit enforces Bubblewrap. If native isolation is present, unknown or failed to start, stop here.

In the sidebar, open the project's **…** menu and choose **External chat**. Choose **New chat…** if a chat is already open. Select an eligible program, check the displayed workspace, confirm the sandbox setting and choose **Create chat**. Press Enter to send the current message or Shift+Enter for a new line. **Stop** targets the current turn. Closing the window leaves the program running. Reopen the same project and choose the chat to check its progress or read earlier messages. Drafts are separate for each chat in this window.

In the CLI, supply `"nativeSandbox":"none"` explicitly only after that confirmation. Use the same Host for every command. Replace the example IDs with the actual values. Pass one UTF-8 JSON object on stdin with `--input -` or use `--input FILE`. The command selects the action. Keep credentials and permission settings out of these objects.

| Operation | CLI command | JSON input |
| --- | --- | --- |
| Create a chat with an optional title | `direct create --input -` | `{"projectId":"PROJECT","registrationId":"PROGRAM","requestId":"new-1","nativeSandbox":"none","title":"Review"}` |
| List a project's direct chats | `direct read --input -` | `{"projectId":"PROJECT"}` |
| List chats from deleted projects | `direct read --input -` | `{"detached":true}` |
| Send a message | `direct send --input -` | `{"sessionId":"SESSION","requestId":"send-1","text":"Review the README."}` |
| Read one chat | `direct read --input -` | `{"sessionId":"SESSION"}` |
| Read earlier turns | `direct read --input -` | `{"sessionId":"SESSION","beforeTurnId":"EARLIEST_TURN"}` |
| Stop a specific turn | `direct stop --input -` | `{"sessionId":"SESSION","turnId":"TURN","requestId":"stop-1"}` |

Use a fresh request ID for each create, send or stop. Reuse it only for an identical retry. Creation returns a `sessionId` and the registration ID and revision. A project read returns these details in `sessions`. Each turn runs the program once in the first project directory and sends only that turn's text. Achbit retains the history for reading. Create a new chat if the registration or workspace binding changes.

Sending is asynchronous. Send and stop return `sessionId`, `turnId` and `status`. A stop request targets only the specified turn. Read the session to check the outcome. Each entry in `turns` includes the original text, status, answer, error and release state. The latest 20 turns appear in chronological order. When `hasEarlier` is true, pass the first turn's ID as `beforeTurnId` to read the previous page. If the status is `unknown`, check the same turn before sending anything again.

#### After deleting a project

Use **External chats from deleted projects** beside the **Projects** heading in the sidebar, even when the project list is empty. Open a chat to read earlier turns, refresh its status or stop its running turn. You cannot create chats here or send new messages. Recreating the project leaves these chats read-only.

For the CLI, pass `{"detached":true}` alone. The original `projectId` in each result identifies where the chat came from. Use its `sessionId` to read the chat and the matching `turnId` to stop a running turn. Retrying an identical request can return its previous receipt without starting work again.

### Create and check a reusable template

Pass one UTF-8 JSON object on stdin with `--input -`, or give `--input FILE`. Look up the shared **registration ID** in `executors list` and choose a stable template ID after checking `templates list`. External executors use provider model IDs. The built-in executor resolves an enabled profile ID or a unique model or display name. See [team templates](team-setup.md). For example:

```json
{"expectedRevision":0,"entity":{"id":"planner","name":"方案策划者","members":[{"id":"plan","name":"方案策划者","registrationId":"codex-local","roleDescription":"分析需求并制定方案","model":"gpt-6.3-astra","effort":"max"}]}}
```

For Codex CLI use `kind:"codex"` with the installed codex executable. DeepSeek Harness uses `kind:"dsh"` with dsh. For DeepSeek Flash use `deepseek-flash` and omit effort for the default. Include `enabled:true` during registration if the user requests ready-to-use executors. A template may have multiple roles, using local role IDs for contacts, managerId and failureReviewerRoleId. Keep optional roleDescription, model, effort, contacts, subscriptions, sendTypes, receiveTypes, canDelegate and canBroadcast only where supported.

Read back `templates list`. Compare name, roles, registration IDs, models and effort. If already correct, reuse it. To update, supply the complete desired definition, omitting the returned entity revision, with its current revision in expectedRevision. On a conflict or interrupted reply, re-read first. Do not overwrite a concurrent change. Verify executor protocol results separately from model access.

- `templates delete --input -` needs templateId, expectedRevision and requestId. Removed IDs cannot be reused.
- `templates apply --input -` needs projectId, scopeSessionId, templateId, templateRevision and requestId, with optional managerId. Pass `rememberAsDefault:false` to apply just to this conversation. Omitting it retains the legacy behavior of also publishing the project default. Reapplying updates roles bound to this template.
- `collaboration set-classic --input -` is opt-in for one active coordinator conversation. With explicit authorization send `{"projectId":"PROJECT","scopeSessionId":"SESSION","requestId":"UNIQUE","enabled":true}`. Use `collaboration show` first. Provide `plannerId`, `workerIds` (an array) and `reviewerId` to reuse members. Choose the main member ID to plan in the main conversation. Missing roles create native Achbit members, including one executor by default. An existing worker can use an installed external CLI. Reuse the same request ID for an exact retry. Enablement allows the coordinator to customize members. For a particular plan, the coordinator can pass `classicWorkerIds` on `projectAssign` to use other eligible conversation members without changing the preset. When planning in the main conversation, assign each part separately. It saves no project default and starts no tasks. Disabling keeps the members and previously dispatched work. Optional `roleModels` overrides the selected members in this conversation only, e.g. `{"planner":"profile-id","workers":["model-id"],"reviewer":"profile-id"}`. Match the worker order exactly. Use null for an unchanged worker and an empty string to inherit. Native members use a profile ID. The center model belongs to the main conversation. Inspect `teamRelations` for configured reporting and contacts, and `teamRoutes` for current directed permissions. A one-sided contact alone does not grant messaging.
- `collaboration set-customization --input -` and `collaboration set-reviewer --input -` take the same two scope fields as show, plus requestId and respectively enabled (boolean) or reviewerId (a candidate member ID, or null for automatic selection). These change conversation policy. Use only with explicit user authorization. Confirm with show.

Use a fresh requestId per operation that accepts it. Reuse it only to retry that exact request. Never include credentials in command JSON.

### Bind a team to local executors

A template can contain only roles, reporting lines, contacts and optional role descriptions. Omit `registrationId`, `model` and `effort` for roles whose executor will be chosen later. The center is the current conversation, so leave it out of the member list. Example input for `templates save --input -` follows.

```json
{"expectedRevision":0,"entity":{"id":"pair","name":"Design and build","members":[{"id":"design","name":"Planner","roleDescription":"Define acceptance criteria","contacts":["code"]},{"id":"code","name":"Builder","contacts":["design"]}]}}
```

Supply `bindings` to `templates apply --input -` or `collaboration set-classic --input -` using the saved role keys. Look up shared executor IDs on this Host. All roles must resolve before installation. This example keeps the project default unchanged.

```json
{"projectId":"PROJECT","scopeSessionId":"SESSION","templateId":"pair","templateRevision":1,"requestId":"UNIQUE","rememberAsDefault":false,"bindings":[{"id":"design","registrationId":"native"},{"id":"code","registrationId":"dsh","model":"deepseek-flash"}]}
```

Bindings can override a default executor, model, effort or roleDescription for this installation. An empty string clears an optional override. Switching executor clears the previous model and effort. A binding cannot change permissions or relationships. For the built-in classic team, use the keys `planner`, `worker`, `worker-2` and so on, and `reviewer`. Pick either bindings or roleModels in one request. The main conversation owns its model selection. Queued or waiting attempts, active native claims and pending process cleanup keep their original executor. Replacing an already running external driver revokes its mailbox access at the next handshake. Model and prompt edits apply to later assignments. An explicitly configured review focus stays advisory. The task owner makes the acceptance decision.

The optional Reviewer prompt is visible and editable under **Configure team → Role prompt**. Clear it to omit extra guidance. Reviewers only report. The task owner decides whether to accept or request changes.

### Forward one result to a teammate

In a coordinator run, use `projectAssign` with member, task and deliverTo. Use `projectWait` for pending work. Inspect the original attempt with `projectInspect`. Its directDelivery separates the send status, acknowledgement and authorized inbox work. Receipt alone does not establish a recipient response. The assignment stays independent of classic team routing.

Use `collaboration resolve --input -` to look up a member and an optional recipient by exact name or ID in the current conversation. Resolve from the assignee's permitted contacts. Use IDs for ambiguous names. An executor registration can run many members, so identify the member who should receive the result.

```json
{"projectId":"PROJECT","scopeSessionId":"SESSION","member":"Planner","deliverTo":"Builder"}
```

For `collaboration dispatch --input -` add a task title and a fresh request ID. Retry only the identical request with that ID.

```json
{"projectId":"PROJECT","scopeSessionId":"SESSION","member":"Planner","deliverTo":"Builder","title":"Compare both approaches and recommend one.","requestId":"UNIQUE"}
```

A coordinator can use `projectAssign` with `member`, `task` and `deliverTo`. The Host pins the recipient ID at dispatch, checks permission again on completion and sends one ordinary message tagged `direct-result` on success. The recipient follows normal inbox and wake rules. The owner gets the usual task receipt. This direct assignment skips automatic classic stages. Omit reviewerId and classicWorkerIds. Failed or cancelled tasks forward nothing. A delivery failure such as withdrawn permission leaves the successful result available and records `task.delivery.failed` on the scoped bus. Renaming a member keeps its appointment. Replacing its executor revokes the earlier appointment, even if the original executor is selected again. Where ordinary messages need approval, the source stays linked to the pending review. A refusal or expired approval records a failed delivery. Query the source task ID to distinguish delivery from completion.

For direct forwarding (`deliverTo`) or a plain directed `projectSend` message, set the optional `deliveryMode` to match the recipient's work. Omit it or use `work` for ordinary delivery with existing tools. `notify` queues information without an automatic inbox wake. Configured event rules still apply. Managed external runs receive mail for the same order. A delivery is acknowledged only after it is received. For a forwarded conclusion, `reviewStatus` reflects the originating attempt at inbox read time. A revision leaves the earlier letter intact. `text` indicates text-only work. For a correlated answer, use the existing `question` message type. Notifications have no reply ticket. A native member handling only text requests can use communication controls without workspace or web tools. A formal assignment or other actionable mail keeps its normal capabilities. External runtimes manage their own tools. Replies, questions and broadcasts retain their existing routing.

### Use saved relationships in one conversation

Start with `templates list` and `collaboration show --input -`. A template defines each role once. Set `managerId` to the parent role key or omit it for a direct report to the coordinator. For peers, add each role key to the other's `contacts`. Delegation also requires `canDelegate`. Filters on sent and received message types can make permission directional. Keep the saved relationships when assigning workflow responsibilities.

For an existing multi-role template, send the following body to `collaboration set-classic --input -` with the real scope, revision and template keys.

```json
{"projectId":"PROJECT","scopeSessionId":"SESSION","requestId":"UNIQUE","enabled":true,"templateId":"TEAM","templateRevision":1,"plannerId":"spec","workerIds":["writer"],"reviewerId":"audit"}
```

This applies the selected template in the current conversation. Existing installations of the same template in that conversation can be updated. It preserves the project default. Read back the resulting member IDs, classicTeam and teamRoutes with `collaboration show`. The planner can instead be the coordinator's actual member ID. Only assignable roles can be bound to stages. To configure an arbitrary hierarchy without automatic stages, use the team template editor.

### Trace only the relevant events

Use `collaboration bus --input -` for an authorized retrospective. Supply `projectId` and `scopeSessionId`. Add `objectId` for an order, task, attempt or message. Use `category` equal to `communication` or `state`, optional `terms` as an array of strings, and `limit` from 1 to 256. Use `beforeSequence` or `afterSequence` for paging. This read never acknowledges mail or schedules an executor. Prefer targeted reads to copying the journal into a model context.

## Choose the source and destination

1. Identify the target Host and operating system. Inspect existing registrations in **Settings → Agent management** and look for the requested CLI on that Host using `command -v` or PowerShell `Get-Command`. Reuse a suitable installation at its resolved path. A program inside WSL, a container or an SSH client machine requires a compatible execution environment on the target Host.
2. If the user supplies a repository folder, use that checkout. Inspect its README, build manifest, lockfile, current revision and local changes. Reuse a suitable build or follow the build instructions for that revision. Preserve the user's changes and branch. If the folder contains several CLIs, resolve which output matches the requested Agent.
3. Use the user's chosen destination. If an installation is needed and no location was specified, propose a persistent user-owned folder and ask before downloading or building. For example, ask “建议把 Pi 安装在 `~/Developer/agents/pi`，以后这个目录可以单独更新。用这里，还是你有指定目录？” On Windows, suggest a path such as `%LOCALAPPDATA%\Programs\ExternalAgents\pi`. Keep executables and supporting files together, outside the Achbit application bundle, disposable session directories and account credential directories. If a vendor installer chooses its own location, tell the user the actual destination before proceeding.
4. When the user requests GitHub source, use the upstream links below or the repository they specify. Resolve the release tag or commit and read its build instructions before running them. For a publisher-distributed CLI, identify the installer and ask whether the official distribution meets a source-build request. Check the OS and architecture against the release. Verify publisher checksums/signatures when provided.
5. Use the available file and Shell tools to carry out the agreed installation. For the running Host's Shell and access rules, read [product operations](operations.md) with the built-in file reader and consult [execution environments](execution-environments.md). Request the permissions needed for that source and destination. A valid build leaves a stable executable, with its runtime dependencies installed. Resolve its absolute path and run the vendor's local version or help command.

For example, if the user asks to build DeepSeek Harness in an empty folder they have chosen, clone `https://github.com/deepseek-ai/deepseek-harness.git` into that folder at the selected release tag. In that checkout the upstream README uses `pnpm install` and `pnpm run build`. Inspect the built CLI package's `bin` entry, resolve the launcher and run its help from a different working directory. Register the launcher path. When the user supplies an existing checkout, begin with its README and revision at the same build step. [DeepSeek build instructions](https://github.com/deepseek-ai/deepseek-harness#run-from-source)

## Choose a registration

| Agent | Where to get the program | How to connect it |
| --- | --- | --- |
| Codex CLI | Build the Rust workspace from the requested revision or use an official release for the target Host. [OpenAI repository and build guide](https://github.com/openai/codex/blob/main/docs/install.md) | Select **Codex CLI** and the `codex` executable. Achbit speaks the Codex app-server protocol. |
| DeepSeek Harness | The official repository provides a pnpm install/build workflow and publishes `@deepseek-ai/dsh`. Locate the installed or built `dsh` entry that works outside the checkout's working directory. [DeepSeek upstream](https://github.com/deepseek-ai/deepseek-harness) | Select **DeepSeek Harness**. The member driver uses its ACP profile. The web profile handles official browser sign-in. |
| Pi | Build the coding-agent package using the repository's development instructions or install its official CLI. [Pi source](https://github.com/earendil-works/pi) · [Pi installation](https://pi.dev/) | Select **Pi CLI** and the `pi` executable. Achbit speaks Pi RPC. |
| Claude Code | Install Anthropic's official distribution for the target OS. [Claude Code setup](https://code.claude.com/docs/en/setup) | Consult its [programmatic CLI](https://code.claude.com/docs/en/headless). Check the installed version's input, output and sign-in behavior before choosing a one-shot adapter. |
| Antigravity | Install Google's official `agy` CLI for the target OS. [Antigravity CLI setup](https://antigravity.google/docs/cli/tutorial) | Consult Google's [headless interface](https://antigravity.google/docs/cli/headless). Keep credentials inside the vendor's client. Use only documented interfaces permitted for the account. |
| Hermes | Use the upstream checkout and its documented environment or official installer. [Hermes source](https://github.com/NousResearch/hermes-agent) · [Installation](https://hermes-agent.nousresearch.com/docs/getting-started/installation) | Consult the [Hermes CLI reference](https://hermes-agent.nousresearch.com/docs/reference/cli-commands) and confirm the installed command's stdin and quiet output behavior before choosing a one-shot adapter. |

Codex, DeepSeek Harness and Pi have dedicated Achbit drivers. For the other recommendations or a user-supplied repository, use **Custom** only with a compatible local program or adapter. The one-shot contract is one task as UTF-8 text on stdin, EOF, a nonempty UTF-8 answer on stdout, and a successful exit. Keep diagnostics on stderr and supply fixed arguments separately. An interactive TUI, an ACP server or a JSON event stream needs an adapter unless the CLI also provides the required plain-text mode. If there is no compatible entry, report what was installed and which interface is still needed. Keep the executable unregistered until a working entry is identified.

## Register from a conversation

Use the installed `achbit-cli` on the Host when the user's task and the current session permit Host administration. First read the installed [operations guide](operations.md) with the built-in file reader. The returned **Achbit product resources** gives `achbitCli` and `hostDataDirectory` for this run when available. Submit Host Shell calls with `requestHostPermission` and a reason that identifies the operation and instance. Use the two returned paths, including `--host-data-dir` on every call. A sandbox's HOME or an unrelated CLI on PATH can point to a different instance.

1. Run `executors list` and check the ID, driver kind, name and executable path of existing registrations. Reuse a matching installation. A matching display name alone can refer to a different installation. For a new registration, choose an unused stable ID and keep it for registration, retries and verification.
2. Run `executors register --input FILE` with a UTF-8 JSON object, or `executors register --input -` with the same JSON on stdin. Use `expectedRevision: 0` for creation. New external registrations in the GUI and operator CLI default to disabled when `enabled` is omitted. The example sets `enabled: false` explicitly. For an authorized update of the same ID, take its exact nonzero revision from the latest list or registration receipt. Send only the fields the user wants to change. The CLI preserves omitted configuration and the Host atomically checks the revision. For example, to enable the verified Pi registration at revision 1, send `{"expectedRevision":1,"entity":{"id":"pi-workstation","enabled":true}}` and verify the saved revision. A list summary can omit arguments or account details. If saving conflicts or the reply is interrupted, list again. If the intended values are already present, continue from that record. If another edit changed the target, resolve that change before writing again.
   For Codex CLI and DeepSeek Harness only, a requested change to the shared registration may set `officialSubagents` to `"allowed"`, `"disabled"` or `null` (driver default). Omit it to retain the existing policy. In **Settings → Agent management**, select the registration, choose **Edit** and set **Official CLI subagents**. Confirm the current setting with `executors list`. This switch controls availability. The classic team's three-helper budget and per-dispatch approvals are enforced for Achbit-managed helpers. Vendor-internal counts and approval prompts depend on the driver. Never enable vendor helpers implicitly.
3. Read back the saved registration and run `executors verify ID` for that ID. Record its current revision and probe result, or the actual error. Registration, verification, sign-in and a successful member dispatch have separate outcomes.

For example, this is a new Pi registration after locating its launcher. Replace the ID and absolute path with the values established on the actual Host. For a Windows launcher in a JSON file, use forward slashes or JSON-escaped backslashes. For a custom program, set `kind` to `custom`, include `"transport": "oneshot-stdio"`, supply the adapter's absolute executable path and encode fixed arguments as an `args` array. Keep credential material in the vendor profile.

```json
{
  "expectedRevision": 0,
  "entity": {
    "id": "pi-workstation",
    "name": "Pi CLI",
    "kind": "pi",
    "executable": "/absolute/path/to/pi",
    "enabled": false,
    "networkAccess": false
  }
}
```

Run each command after inspecting the previous result. In Bash, set `cli` and `dataDir` to the returned Host paths and `requestFile` to the prepared file's absolute path. This example passes its bytes as stdin.

```bash
"$cli" --host-data-dir "$dataDir" executors list
"$cli" --host-data-dir "$dataDir" executors register --input - < "$requestFile"
"$cli" --host-data-dir "$dataDir" executors list
"$cli" --host-data-dir "$dataDir" executors verify pi-workstation
```

In PowerShell, use the call operator with the same three variables and pass the UTF-8 JSON file directly. Use JSON encoded as UTF-8 without a byte-order mark for compatibility with Windows PowerShell. Check `$LASTEXITCODE` and the response after each call.

```powershell
& $cli --host-data-dir $dataDir executors list
& $cli --host-data-dir $dataDir executors register --input $requestFile
& $cli --host-data-dir $dataDir executors list
& $cli --host-data-dir $dataDir executors verify pi-workstation
```

## Register in Settings and check readiness

A user can complete registration in Settings, and a session with desktop access can operate the same form. After CLI registration, select the existing row and continue with any outstanding verification, sign-in or dispatch check.

1. Open **Settings → Agent management → Add external Agent** on the target Host. Select the Agent or the custom entry, then choose the source.
   - **Use an installed program** opens a path picker on that Host. Enter a name, the executable's absolute path and, for a custom adapter, its fixed arguments. Choose **Save and verify**. If verification reports a missing program, repair the path on the existing registration and verify again.
   - **Set up from local source** accepts a repository directory. **Install from the official source** uses the publisher's distribution. Both accept an optional installation directory. Choose **Preview setup message**, edit the instructions, then choose **Send and start setup**. That action opens an independent Achbit conversation and sends the reviewed text. The user can continue there or reopen it from conversation history or **Setup chats**. A session that already has the user's setup request can follow this guide directly.
2. Select the saved row and choose **Verify executable** or, after a failed check, **Retry verification**. Both actions work for a disabled registration. Record the result for the current revision and executable. A dedicated driver checks its protocol. For a custom executor, the CLI verification receipt has a top-level `"scope": "installation-only"`. It confirms that the executable exists and passes the platform’s file checks. An actual dispatch checks its stdin, stdout and exit status. On Windows the Host supports Codex and DeepSeek account operations. Managed dispatch on Windows supports only a custom native `.exe` with `oneshot-stdio`. Interactive drivers require the Unix backend. Program verification and sign-in alone do not establish dispatch support.
3. For Codex and DeepSeek Harness, use **Check sign-in** on the registered executor. If sign-in is required, use **Sign in** and let the user complete the vendor's browser confirmation. Read back the status through the same registration. New Codex registrations in the GUI and operator CLI default to the local official CLI profile when the account source is omitted (`accountProfile: "official"`). Select a dedicated registration profile if the user wants a separate vendor login. DeepSeek defaults to a dedicated profile and also supports selecting the local official profile to use an existing vendor sign-in. Keep passwords, tokens and `auth.json` in the official client. For other CLIs, use the publisher's supported login/status procedure. More on [external CLI accounts](model-services.md#external-cli-accounts).
4. When the user wants to dispatch work and the program check succeeds, choose **Enable runner** and verify the new revision. Select this executor for an enabled member of the intended conversation. To verify actual execution, dispatch a harmless task with known expected output and read the result in the member's session.
5. Give the user the source and revision/version, install path, registration name, enabled state, probe result and any observed sign-in or dispatch outcome. If a step fails, identify the failed step, preserve the original error after removing secrets and retain the completed work. Retry from that step. A registration and its verification apply to that Host. Team membership, member execution permissions and each conversation's history have their own scope.

To remove an external registration, open its detail, choose **… → Remove registration** and review any references. Reassign the listed members, defaults or templates and allow active work to settle before confirming. Removal clears the Achbit-managed registration and its private directory. The executable, source checkout, shared official login and conversation history belong to their respective owners. Adding the same ID creates a fresh registration identity.

### macOS collaboration sessions

New Pi, Codex and DeepSeek Harness registrations use the CLI's own account, project working directory and tool permissions. The registration editor can select the Achbit-managed environment for an existing workflow. Existing registrations keep their saved behavior. A protocol verification records the adapter's supported operations. One-shot registrations report an empty list of in-turn requests.

Choose **Team** in the sidebar. On the **Project collaboration** card, use **Open project collaboration** to manage members or the gear to open **Collaboration settings** for this conversation. Enable full member configuration there to allow the coordinator to create members from registered executors. When appointing a member, the coordinator can name previously appointed teammates as reciprocal contacts. It can also connect two of its appointees later with `projectConnectMembers`. These links apply to this conversation and follow each member’s message-type permissions. The same page holds its failure reviewer, message review routes and duty sources. A task addressed to a member goes to that member. The coordinator can delegate by role and, with the conversation’s custom-member permission, appoint an installed CLI or a registered executor. A private built-in driver uses its installed name (`pi`, `codex` or `dsh`). Use a registration to select an installation at another path.

Business messages wait in the recipient’s inbox. A running member receives them through a new vendor turn after its current turn finishes. A question from the running CLI appears in the main conversation and the member’s execution. Answering it resolves the original request on the active protocol connection. Open a bus event for its full message and receipt, then follow its member and attempt to the execution history. After an interrupted process, a new attempt may use a saved checkpoint. A live vendor turn can only receive answers while its original connection exists.

### Deleting the owning conversation

Deleting a conversation cleans only the member histories that Achbit owns for that conversation, not an executor's shared login or an unrelated conversation. A member still executing or awaiting a reply can block deletion. After a reply transfers execution to another attempt, the earlier waiting segment remains in history; it does not block deletion once the rest of the work has settled and process release is confirmed. If a CLI cannot confirm release, Achbit reports the cleanup failure instead of marking the histories deleted.

Codex release uses its app-server on supported Unix hosts. DeepSeek and Pi cleanup removes the conversation's managed local history; it does not claim to erase copies kept by a vendor service. Closing a running vendor session and removing its saved history are different operations.
