# Product operations

Use this guide to operate the current instance of Achbit. The [runtime manual index](README.md) lists guides by task. For work in a project, follow its own Agent Skill conventions.

## Architecture at a glance

The Session owns the Agent Loop, conversation journal, model requests and context compaction. The Kernel verifies tool bindings and permissions, executes operations and records their outcomes. The Host assembles services and owns processes, storage and credentials. The CLI, TUI and GUI submit input to the same Session and display its recorded facts.

Skill discovery provides names, purposes and entry locations. A file-backed Skill is guidance, not a new tool or a permission grant. Its body comes from an actual reader. After compaction, applicable recorded references precede the conversation summary and current task.

## Tools and validation

- Use CLI/MCP for program operations and GUI tools for interface actions or visual confirmation. A program having a GUI does not make all its operations GUI tasks.
- Without a `workspace` override, relative paths use the default working directory: the project's first configured source folder, or the session directory for a new conversation without source folders. Attachments supplement that project. Use a supplied absolute path directly. For a relative attachment reference, keep its listed workspace and path together. Later calls still default to the original directory. See [working directories and attachments](execution-environments.md#bindings-and-update-timing).
- `fs.read` offers paged UTF-8 text and bound directory listings (`.` lists the root); the available workspace Shell can also search or read multiple files in one command. Choose according to the task and the current permissions. Read a supplied path directly in its referenced workspace. Resolve a file-relative link from the referring file, not the shell's current directory; a repository's display name is not a path prefix. For an unknown path, list a known bound directory or search the selected workspace first, then use that result for a read in a later batch. A `NotFound` describes that lookup, not permission denial or evidence to try a different root. Use the returned cursor for the next page; use file tools for project edits and deletion. Use the project's declared environment for commands.
- Ordinary tools support a single call or multiple calls in a Provider response; each retains its own input, permission check and result. Use one `fs.edit` call for related replacements in the same file. Its input adapter accepts an edits array, a single edit object, JSON-encoded edit data, or a top-level `oldText`/`newText` pair and normalizes them before execution. Exact matching, atomicity and access checks stay the same.
- One or more `agent` → `send` calls may share a turn with ordinary tools and up to one `todo.update`; `agent` → `models` also allows ordinary tools. Each call keeps its own result and checks. A failed delivery does not block a valid file read, and a failed read does not resend a message. Async `spawn` and `assign` do not mix with ordinary tools; an exclusive control must run alone. An incompatible batch or a second Todo update rejects the whole turn’s calls before execution. Nothing splits or retries it automatically.
- Preserve actual results: rejected input was not executed; approval is not execution; a dispatched action with a failed observation is not a fully verified action. For a past action, check its terminal tool record; for a model request, use its `providerRequestId` in the [Session query guide](session-query.md). Correct the reported cause instead of repeating an unchanged failure.
- A complete file or Skill read returns its text as-is (including an empty file). Directory listings and partial reads return entries or text with the continuation cursor. Successful tool replies contain the operation result; errors retain the cause and any known partial effect. Permission decisions remain in the journal. The working agent receives denial reasons and newly granted scopes when relevant.
- Live output is bounded. Inspect the returned full-output paths when needed; do not rerun a command just to recover its log.
- For Achbit Debug control, read [Debug control](debug-control.md). Direct tool/UI operations do not need an Agent task.

**Default tool composition.** Minimal mode uses four slots: Read, the selected platform Shell, Edit and Write. Either Read or Shell can inspect files under its own permissions. New Full runs use the same core names and working rules, with the additional operations of their recipe; this does not grant every tool.

**File and command limits.** `read` takes `offset`/`limit` for lines or directory entries and `startByte` for file continuation. Its Kernel text window defaults to 256 KiB and 2,000 lines, explicitly up to 1 MiB and 5,000 lines. File access requests, Shell permission fields and model budgets follow the actual binding and policy. Shell command text and each `oldText`/`newText` are limited to 16 KiB of UTF-8, not 16,384 arbitrary characters. A single exact-edit transaction admits up to 128 items; the entire normalized core call must fit in 1 MiB. Related edits are not split automatically.

The Kernel names for basic file, Shell and web operations are `fs.read`, `fs.write`, `fs.edit`, `fs.delete`, `bash`, `powershell`, `web.fetch` and `web.search`. Canonical names in the journal are not extra callable tools. Deletion and known-URL fetching have their own effect checks.

**Other runtime tools.** Use the names and arguments declared for this request. The recipe, phase, workspace and prepared capabilities determine which of these operations are callable:

| Task | Operations |
| --- | --- |
| Manage a running command | [`process`](managed-processes.md) starts, waits for, inspects or cancels a job. |
| Discover a plugin or read a Skill | `plugin.search` finds entries; `plugin.activate` prepares selected entries for the next request. Use `skill.read` for a bundled Skill named by that tool, or the file reader for a file-backed Skill entry. |
| Inspect recorded work | [`session.read`](session-query.md) reads records within its declared scope; it does not resume the task. |
| Deliver output | `artifact.prepare` archives a file; `artifact.preview` registers a live URL without verifying it. `artifact.present` puts the selected result in the outputs table. |
| Report progress or ask for a decision | `todo.update` replaces the progress list; `interaction.request` asks the user. Neither grants execution permission. |

`session` is a separate scheduling and waiting control, not the history reader. When declared, use `action: describe` for its operations and arguments, `schedule` to arrange a follow-up, or `wait` to pause. Delegation (`agent`) and Plan publication (`plan.publish`) likewise depend on the recipe and phase.

**Search for a newly prepared run.** Excluding `web.search` in the recipe or denying network reads leaves no search tool. When permitted, the run has one search executor: supported Provider-hosted search with direct network-read permission, or a callable Kernel adapter; otherwise none. The model profile’s hosted-search switch does not disable an independently configured Kernel adapter. `web.fetch` reads a supplied URL, not search results; Shell networking has its own permissions and is not a fallback for denied search.

Choose **Computer Use** for a page in Achbit’s Reader or a native window. Reader tools need the originating GUI; desktop control needs its helper and OS permissions. Inspect the target first. Native coordinate input needs a foreground observation; if input was dispatched but its screenshot failed, observe again rather than repeating it. For a tab already open in the user’s Chrome, choose **Chrome** instead: allow Chrome’s connection prompt if intended, then identify the tab by its returned `pageId`.

Paste PNG, JPEG, GIF or WebP images into the GUI composer to add removable thumbnails. Each [image attachment](model-services.md#image-attachments) can be up to 8 MiB after preparation. For larger sources up to 32 MiB, pasting sends the original to the connected Host for resizing, including the remote Host over SSH. This step does not archive the image or send it to a model. Sending the message uploads the prepared attachments, even for image-only messages. A failed upload preserves the draft for retry.

User images and GUI observations supply pixels for one successful request. Later requests retain references; `session.read` with `view: images` and exact current-session image IDs reopens them. A live thumbnail, file path or presented artifact is not model visual input.

## Settings and extensions

For tone and formatting, use [reply preferences](model-services.md#reply-preferences) in **Settings → Agent behavior**. These are stored separately from the system prompt saved under **Custom instructions**. Fonts and text size are display preferences and can also change how earlier messages look.

For **Settings → Agent management** (设置 → Agent 管理), follow [executor and role template setup](external-agent-setup.md). Read this installed guide with the built-in file reader, then use the supplied `achbitCli --host-data-dir <hostDataDirectory>` with Host permission for that instance. Start with `executors list` and `templates list`. `templates save` stores reusable definitions. `collaboration show` reads one conversation’s settings. For temporary conversation members use the coordinator controls. Do not inspect the Achbit source, write storage, call private endpoints or operate the GUI to configure supported settings.

In Achbit, **global prompt** (全局提示词) means the user's saved **Settings → Agent behavior → Custom instructions → Edit** (设置 → Agent 行为 → 自定义指令 → 编辑), key `agent.systemPrompt`, unless the user specifies otherwise. To review or shorten it, run `achbit-cli --host-data-dir <hostDataDirectory> instance` and read just that field from the returned `settingsPath`. The saved text is appended to the built-in instructions of the next main-agent task in full or minimal mode. Editing or clearing it does not change a run already in progress. It is not copied into delegated agents or used for permission decisions. Project `AGENTS.md` and Skills remain separate.

For self-development and installation, use the current Host CLI: `plugins capabilities`, then the needed `plugins guide` / `plugins template`; `plugins inspect`, `install`, `update`, `enable`, `disable`, `remove`, and `status` share the Settings operations. Target an existing instance with `--host-data-dir`. Read both registration and actual application state. New registrations enter discovery at the next model request in the same run; installation does not grant task activation or permission. See [plugin development and updates](plugin-development.md) for installation and verification.

Use `plugin.search` for task capabilities and file-backed Skills. Search a known URI directly or use short keywords. All keywords must match the same entry. Search includes declared operation names when available. Exact identifiers and names come first. For a matching enabled plugin, pass its URI to `plugin.activate` and use the tools declared on the next request.

When a capability is missing and search returns `details.setup`, invoke the offered `plugin.install` or `plugin.enable` with its `registrationId`. The permission card handles the decision. Skip any extra chat confirmation or manual setup steps. On success, continue the task with the newly declared tools. If denied, respect the decision for the rest of that task. Never bypass it through Shell or another installation path. Account sign-in and execution permissions remain separate. See [in-conversation setup](../plugins/pdf-reader-pilot.md#in-conversation-setup).

Discovery starts at the primary project folder. A verified file or directory read introduces that path's chain up to the bound project root. The nearer project declaration wins; within a directory, use the project’s `.agents/skills` convention first, with `.achbit/skills` as a fallback. Project instructions may link to a local Skill bundle or collection. Both `<name>/SKILL.md` bundles and flat `<name>.md` files declare `name` and `description`. User Skills live under `<config_dir>/user/local/skills/`; add other locations via `skills.mounts`. `skills.autoLoad` controls automatic summaries, independently of explicit search or selection. The header must be closed YAML with top-level text fields. Entries marked `disable-model-invocation: true`, symbolic links and invalid entries are not offered for model activation. A matching explicit mount keeps its mounted URI; disabling that mount does not expose the file under a project URI. A flat file (including a collection's own `SKILL.md`) grants read access to that file only; a selected bundle can include its own references. Changing bound directories updates discovery for the next request, not the already-issued request or the run's frozen `AGENTS.md`. Project-only entries have no settings or `@` picker entry. For specialized tasks, use an already callable tool or search for the format or operation before building a replacement or installing a helper. Shell, including batch file reads, remains subject to its own permissions; a denied action does not become authorized via Shell. All keywords must match the same entry; if none of the results does the job, even when others matched, shorten the query or browse without `query`. Follow `nextOffset` only when needed. Core tools such as [`process`](managed-processes.md) and [`session.read`](#models-and-context) have no plugin to install or activate: check the current task’s tool declarations.

Introduce Documents, PDF, GitHub, arXiv, Containers and other discoverable capabilities when the task needs them, not as a list in every request. One `plugin.activate` call can include several discovered URIs and share a response with independent, already-declared Kernel tools, but not other Session controls. Those tools use their original bindings and permissions; activation follows their foreground results, including any approval decisions. A failed call does not undo successful siblings. Use newly activated tools only after their declarations appear in the next request. Search does not start programs, and activation is neither permission nor execution. Explicit selections and supported link or attachment readers keep their existing paths. Session Diagnostics requires an explicit first user selection; Chrome and Computer Use remain separate.

In the GUI, type `@` in a message (including directly after Chinese text), or choose **+ → Plugins**. Search by name and select an item by clicking it or pressing Enter. Its chip confirms the draft contains a reference; it does not grant permission. Read the `achbit-documents` reference with `skill.read` when offered. The guide comes from the selected Documents release. Selecting this reference leaves the renderer inactive. A file-backed Skill instead supplies an entry path to read after activation. Typing or pasting a name without selecting a candidate does not create a reference. The picker lists installed registrations. Project Skills appear as scoped references and can also be found with `plugin.search`.

| Source | Registration |
| --- | --- |
| Local CLI tools | `plugins.sources`, `achbit-tool.json` |
| Hosted services | `plugins.services`, `achbit-service.json`; manage in Settings → Plugins, not in the task picker. Host owns the process while enabled. |
| External MCP | `mcp.servers`; include a useful capability `description` |
| Custom Skills | `skills.mounts`; folder or `SKILL.md` |
| Project Skills | `<workspace>/.achbit/skills`, `<workspace>/.agents/skills`; discovered per bound workspace, no registration |
| Display plugins | `workbench.uiPlugins`, `achbit-ui.json`; see [UI plugins](ui-plugins.md) |

For importable artifacts, manifest fields, invocation and cleanup rules, see [Plugin development](../plugins/README.md).

Settings switches/selections save immediately; numeric fields commit with Enter. Text edits and new connections retain Save/Create. Saved runtime configuration generally applies to the next run; selected Skill/CLI-plugin content is refreshed before the next request. In-flight calls keep their captured bindings. Relevant permission revocation is checked before execution.

### GitHub

The GitHub plugin works with github.com. Public reads do not require an account. Use `requireAuthentication` for known private resources; a 404 does not distinguish a missing resource from one the account cannot see. Code search, Actions job logs and writes require authentication. In the conversation or **Settings → Plugins → GitHub**, link the active `gh` account on the connected Host or sign in through the browser. Browser sign-in can switch the Host's active CLI account and git protocol. Disconnecting the plugin does not log out of `gh`. From an interactive terminal use `achbit-cli plugins github link`, `login` or `cancel` on the same Host, then answer the pending request. Never paste credentials or a device code into chat.

Opening the GitHub panel or returning to the window refreshes the Host binding. Switching accounts in `gh` alone leaves that binding unchanged. If the binding or sign-in changes before you disconnect or cancel, Achbit keeps the new state. Check the refreshed account before trying again.

Connecting from a read request resumes that call once. A write requires a separate, explicit per-call decision even with external tools allowed. Verify the login with `github.auth.status` and review the target and arguments. The authenticated login must match `account`. Review and merge require the reviewed head SHA; merge also checks the base and branch deletion policy. Check remote state after an unconfirmed result rather than repeating the write. A GitHub connection is not permission to push local Git branches.

For issues, PRs and reviews follow the target workspace's instructions, contribution guide and applicable templates first. The two example Markdown bodies on the create tools are fallbacks only, not required formats. Preserve live edits and use the target project's language and checks.

## Execution approval

When the Session service reconnects to the same Host, you can answer an outstanding approval as usual. After a full Host restart, inspect the original request and choose **Stop this run** or **Check again and continue** when offered. In the CLI and TUI, use `/cancel` or `/reassess`. Rechecking stops the previous run and asks the model to reassess the original task in the same conversation. This sends a new model request. It does not approve the displayed operation. Review any new request separately. If an earlier follow-up was still queued, stop the run and review that message before sending a new request. If the earlier execution or cleanup is uncertain, inspect the recorded results before taking further action.

The **Review for me** preset allows network reads directly, keeps Shell execution scoped to the workspace, and delegates commands needing additional permission and external actions to the approval model. Plan settings, engineering decisions and command rules stay independent. Custom network policies can still ask, delegate review or deny. Existing saved settings are not migrated automatically. Web-tool access does not grant Shell networking or Host execution.

Delegated execution review may read the current conversation and related files in its bound workspaces before deciding. It uses the existing `session.read` and `fs.read` tools, including project rules and earlier user corrections. File evidence identifies the workspace and relative path together; a missing path in one workspace is not evidence that it is missing elsewhere. Recorded preferences help interpret the task but do not grant permission. Other sessions, write tools, desktop control and network tools are unavailable to the reviewer. A read that needs additional permission remains unexecuted and is reported as missing evidence, without recursive approval.

Reviews make at most six evidence rounds, then return allow, deny or ask for the specific missing evidence. Their input budget follows the configured reviewer model's context window and output reserve. Repetitive accessibility errors are grouped with a reference to the original tool record; the complete user instructions and proposed operation are retained. A manual decision or permission change stops obsolete review work. Plan approval remains a separate decision.

For long original text, use `session.read` with `view: messages` plus `messageId`, or `view: tools` plus `recordId`, and follow the selected field's `nextOffset`. List excerpts remain bounded; a truncated excerpt does not prove that the omitted content was checked.

## Plans and task progress

Plan approval defaults to off. Choose manual or delegated approval in permissions, or use `/plan` for one task. Use a Plan when project changes need new or expanded authorization; existing authorization does not need to be reconfirmed for every implementation detail. Plan approval, execution permission and engineering decisions are separate. In normal work, the default engineering setting asks the user to choose between materially different routes. Delegating the route still leaves missing requirements with the user. Read-only investigation needs no Plan. Session-managed drafts have their existing file access.

Workspace Shell keeps project files read-only; declare test/output directories in Plan `writablePaths`. Host Shell has broader host-user access. With an active Plan or Plan approval enabled, each Host call needs its own approval; a Plan or reusable grant does not replace it. See [execution environments](execution-environments.md).

Delegated execution review uses the original authorization, exact operation and bounded evidence. The Kernel may offer `runFiles` for an additional read-only file scope: approval then permits that exact scope in the same task and file environment, including later file reads or Workspace Shell commands, until revoked or the task ends. It does not authorize sibling paths, writes, network or Host execution. Other delegated approvals remain call-only. Neither kind approves a Plan or answers a question. Preserve review errors; unavailable or uncertain review requires human handling. Mandatory user constraints and the complete operation take priority over optional history. A preparation failure means the review model was not called.

For meaningful multi-step progress, `todo.update` replaces the complete list of `pending`, `inProgress`, `completed` or `blocked` items. Skip trivial or unchanged updates. Todo grants no permission and does not gate completion; retain unfinished items honestly.

Use `interaction.request` alone to ask a necessary question. `mode: continue` permits independent work; confirmations wait. Silence is not a choice, and unanswered questions keep the run pending.

## Agent delegation and Reader

Call `agent` with `action: models` for the current operation schemas. When enabled, delegate useful independent work with enough context, scope and expected evidence; keep short or coupled work local. Use collaboration for communicating teammates and assign one writer per shared file. For an independent review, spawn a new analysis member with only the evidence it needs; assigning an existing member keeps that member’s context. Neither selection grants access beyond the task’s permissions.

The built-in templates are `analysis` (read exact file references, return findings, and send questions to its task owner) and `collaboration` (also communicate with teammates). Permissions and runtime configuration inherit from the parent within each template's tool selection. Per-task tool, permission and Loop overrides require **Full configuration** in the main conversation; ordinary members select configured templates and cannot override permissions or Loop configuration.

For task-local teams, the root can give direct peers a shared `peerGroup` and a worker a closed `helpers` menu with per-template limits. `fileScope` narrows the permitted workspace file effects; it never grants writes. See [task-local teams](model-services.md#task-local-teams) for a front-end/back-end example. Quality review is ordinary delegated work, not execution approval.

Use `spawn` with `delivery: async` to overlap independent work after child startup, or `delivery: wait` when the next step depends on the child. A child can send findings or questions with `agent` → `send`, continue independent work, or use `session` → `wait` when it needs a reply. Messages interrupt result waits; final results arrive automatically at a model request boundary. Do not repeatedly query status to drive collaboration.

Await final results and verify them. Completed tasks release execution automatically; the coordinator uses `assign` to give an idle retained member another task with its original Session, model and configuration. `close` retires an idle member, not an active task. Use `cancel` for owned active work. `send` delivers a message to an active task, not authorization or a new assignment.

**Temporary subagent capacity.** If `spawn` or `assign` would exceed a limit, supply `requestCapacity` with the reason this assignment cannot wait or reuse an idle member. Within budget it runs normally. Above budget a single approval shows the affected limits, current usage and requested totals. With **Review for me**, an independent, tool-free reviewer decides allow, deny or ask, with a reason. Uncertain, invalid or unavailable review goes to the original human approval; other permission presets ask the user directly. An approval applies only to that dispatch. Session rechecks the limits before startup; it does not change saved settings, override a helper limit or authorize tools, Shell or a Plan.

Each root conversation retains its own model, reasoning effort and subagent settings. A new conversation copies the last explicitly edited configuration. Viewing, resuming, sending a message or using `/focus` in an older conversation does not replace that default. Changing one conversation does not rewrite its peers. A running task keeps its captured declarations, quotas and delegation settings. Changing the conversation selection takes effect on its next task, without cancelling existing subtasks or removing history.

The main conversation presents a subagent’s question or confirmation in its normal composer question panel, including a question that allows the child’s other work to continue. The panel names the child. If you are composing a message or handling your own decision, the **Pending decisions** button lets you choose when to open the child item. **Review later** returns to the main composer without answering. Messages between agents are not user decisions.

If a subagent needs execution permission, the main composer displays the original child request with the same permission controls as a main-session request, rather than opening a modal. With delegated review, the configured approval model acts first; only a request handed back for human review needs attention. Allow or deny addresses that exact child operation and its offered scope. Postponing does neither. Child Plan review retains its separate dialog. A coordinator’s message can confirm that work is ready, but cannot grant execution permission.

In the CLI or TUI, `/reply 1` allows a single pending human approval and `/reply 2` denies it. If several approvals are pending, use `/reply --approval <approvalId> <decision>` with the ID shown beside the operation. A model review is not a pending human decision. If the selected request changed, inspect the current decision before replying.

In the conversation, routine subagent updates are folded into a summary. Expand it to see the original events in order or open an agent in Reader. The count is of distinct agents, not update messages; pending decisions remain actionable.

Reader's Subagents view inspects recorded work without resuming it. Closing that view does not cancel the task. Review a child's actual pending decision rather than treating its report as approval.

## CLI sessions and preferences

Run `achbit-cli help delete`, `help config`, `help plugins` or `help chat` for offline help.
Use `sessions --json` to find a session ID and `new --json` to create one without opening chat.
With no argument, `resume` displays the list and prompts on a terminal. Use `resume --last`
for the most recently updated session on this Host, or supply an exact title or full ID.

```sh
achbit-cli status --session 'session:...'
achbit-cli rename 'session:...' 'Build notes'
achbit-cli fork 'Build notes'
achbit-cli move 'session:...' none
achbit-cli config list
achbit-cli config get agent.windows.sandbox
achbit-cli config set agent.windows.sandbox=windows-mxc
achbit-cli config set agent.windows.sandbox windows-lpac
```

`fork` branches from the most recent assistant reply. Use `branch` for a particular message.
`move` changes the project classification, leaving directory bindings intact. Use a project ID
or `none` to move a session to the independent list.

`delete <session>` permanently removes the selected session and its children after confirmation.
Use the full ID or an exact, unique title. Use IDs for numeric, duplicate or option-like titles.
Scripts must pass `--yes` explicitly. The Host can refuse a deletion, including when a session
is active. Inspect `status --session <id>` and `sessions` after an interrupted request.
The CLI never forces a cleanup or edits the store directly.

In chat, `/status`, `/rename <title>` and `/move <project-id|none>` use the current session.
`/delete <session>` always needs an explicit target and confirmation on a separate line.
Use titles without quotes in chat. `/resume` also accepts a number from the last displayed
list. Use `/fork [message-id]` to open the new branch.

`config` and `/config` expose the same common scalar preferences. `settings` is an alias.
Only keys returned by `config list` are supported. The Host validates and persists a single
change and returns its activation timing. A Windows sandbox preference affects subsequent
native runs. Use the existing connection commands for credentials.

## Host lifetime

```sh
achbit-cli sessions
achbit-cli read --session 'session:...'
achbit-cli resume 'session:...'
achbit-cli new -C /absolute/workspace
achbit-cli start-host
achbit-cli stop-host
```

GUI, CLI and TUI share the Host. After a local desktop window connects, closing the window or quitting the GUI leaves that Host running. Reopening the app reconnects to it. To stop both the desktop and its local shared Host, choose **Settings → About → Quit Achbit**. The confirmation explains that other clients will disconnect. Active work or unsaved settings are shown before shutdown. If the local Host stops responding or normal shutdown fails, the dialog offers **Force Quit**. Confirming interrupts work on that Host and closes the desktop. Interrupted runs may still need cleanup after the next launch. The action does not shut down a remote SSH Host. `achbit-cli stop-host` also explicitly stops the selected Host.

A Host used only by ordinary CLI/TUI clients still exits after the last client disconnects and no work remains. Running tasks, in-flight cleanup and tasks waiting for decisions remain work. A recorded cleanup failure by itself does not keep an automatic Host alive or count as a successful release. An explicitly persistent `start-host` still requires explicit shutdown. Reading history does not resume execution or recover lost runtime bindings.

**Settings → General → Prevent idle sleep during tasks** (`workbench.preventIdleSleep`, on by default) applies to work from all clients sharing the Host. Achbit requests that the system stay awake during execution and timed waits. Idle sessions and tasks only waiting for your input do not keep it awake. Turning the setting off releases Achbit’s request without stopping a task; turning it back on applies to work already in progress. It does not keep the display on or change the system’s power settings.

[Opening a saved conversation](conversation-reading.md) describes the desktop’s complete local timeline, cached reading positions and previews, and the explicit transcript and revision-window APIs.

Switching conversations changes the view, not the previous task. Reopening a GUI does not retarget a waiting run; **Continue in this window** explicitly rebinds future requests. Earlier pending calls retain their original target. Observe again after rebinding.

## Models and context

Use [model services](model-services.md) for profiles, authentication, images, context settings and usage. The selected model/environment is captured for a run. A slow request alone does not prove a stuck Loop; inspect its Provider/tool result and original error.

To read another conversation from an Agent task, include its exact `session:…` ID in your message. For a caller-assigned ID use `sessionId="..."`. The history reader targets those user references. Archived images and child workdir resources have their own scoped views.

For diagnostics of the current task, explicitly select **Session Diagnostics** in the composer plugin picker, or start the task with `achbit-cli ask --plugin plugin://session-diagnostics@builtin "Inspect this conversation's context"`. Its `session.diagnostics` operation uses the current session. The model cannot discover this plugin by itself. After the user selects it, later plugin-enabled runs in the same conversation inherit the selection while it remains enabled. Other conversations do not inherit it. CLI, GUI and Debug user-facing inspection use the Session query API directly.

Continue in the same conversation with an ordinary message. For example, after a review, “apply the proposed fix” asks the agent to edit within that scope. Other constraints still apply.

In the GUI, tool approvals and questions appear above the message composer. Use the prompt’s controls to approve, deny or answer. You can queue a separate follow-up in the composer while a request is pending. The follow-up leaves the decision open and any model review running. A formal Plan has its own review dialog.

Use `/plan <work>` when you want a plan before execution. Confirm the proposal, request changes, or cancel. Confirmation continues the same run without changing other tool permissions. The next run uses the saved Plan preference.

The composer’s **Workflow & permissions** menu groups Plan confirmation and engineering decisions under **Workflow**. **Tool access** covers reads in bound directories, command approval, execution scope, network reads, and external actions. Active grants can be revoked from the menu. In Settings, change the workflow defaults under **Agent behavior**, and change tool policies or command rules under **Tool permissions**.

Use `/focus <topic>` after a run ends if you want to summarize earlier context around what comes next. Ordinary follow-ups need no `/focus`. Compression does not delete history or grant the model new read access. For the current conversation use the diagnostics or user-facing read interface above. When `session.read` offers a historical target, start with its summary and use the returned IDs and cursors for the relevant messages or tool results.

Summary/tools views include input rejections and permission-review decisions. Use an exact `providerRequestId` in the context view for recorded review details. `contextPrepared: false` identifies a preparation failure, not a model response. Approval resolution still needs the linked execution record to establish the tool outcome.

## Attachments, file links and notices

In the composer, choose **Files and folders** to attach several folders in one selection. Select files separately if you want both kinds in the same message. Each folder counts as one of the eight attachments. Its contents are not uploaded. A message body over 32 KiB in UTF-8 uses one of those eight slots, leaving seven for files, folders and pasted attachments.

File and folder attachments have separate open and remove controls. Click a folder to open that directory in the system file manager. Click an image to enlarge it over the current conversation; Escape closes it without opening a Reader tab or editor. Other files, including HTML and PDF, follow **Settings → Files & preview → Open files with** (Achbit Reader or Visual Studio Code). In Reader, ordinary HTML is read-only and PDFs support paging. Previewing a draft attachment does not send it or create a Session.

A submitted directory becomes a workspace binding when consumed; a file attachment allows direct reading of that file. Other files and directory listings require their own access. A replacement directory or symlink gains no access through the original file reference. Neither attachment grants writes. Local references point to original files; pasted text and archived artifacts are snapshots. Supplemental input reaches the current task after the applicable request/tool boundary.

Use readable exact file links with optional line/column. Relative paths belong to a bound root; ambiguous roots require a choice. For another Agent, prefer an explicit reference or absolute path. A copied path is not an access grant.

The Reader tree supports right-click/Shift+F10 to preview, copy name/relative/absolute path, reveal, open in VS Code or add a draft reference, subject to Host capabilities. These actions do not wait for preview loading. References are not automatically sent. New, rename and delete are not tree actions.

Resource subscriptions are shared per Session; one unavailable file does not fail unrelated resources. Reload re-establishes a failed watch/read. Collapsing Reader retains tabs; closing a browser tab closes that page. Image thumbnails use the image content, not empty viewport background; HTML thumbnails have bounded dimensions without resizing the operating page.

## Reading and appearance

Use the search field in **Settings** to find a control by name. Select a result to jump to it. **Esc** dismisses an open dialog or clears a search first. At the top level, press **Esc** or use the close button at the upper right to return to the workbench.

Settings → Appearance controls fonts, sizes and colors. The default is System. Existing saved choices still apply. Select a bundled Achbit font or enter a local family name. Advanced font settings allow separate choices for the interface, reading and terminal text. Preset changes apply immediately. Confirm custom names to save them. TUI `/font` lists choices and `/font follow` rereads the shared preference. `achbit-tui --in-place` uses the current terminal.

For a new terminal Session use `achbit --minimal -C .`, `achbit --minimal ask "Explain this project" -C .` or `achbit-tui --minimal -C .`. The shortcut applies the existing `/simloop` Session command before the first task. It does not select the GUI's permission-bearing minimal creation preset, change global settings or grant Host Shell access. Use `/fullloop` to restore the creation recipe, subject to its existing ceiling. An existing Session is never rebound by this flag. Run `achbit path --help` for opt-in user PATH registration.

When stdin and stdout are terminals, CLI chat keeps native scrollback and TUI keeps its full-screen view. Both support grapheme/cell-aware cursor movement, Home/End, Delete, Ctrl+W, Alt+U undo, Alt+Enter newline, local Up/Down recall and Ctrl+R reverse search. Use `@` to choose a scoped file or plugin. In the `@` menu or reverse search, Enter puts the selection in the draft. Press F2 to review pending human approvals and Esc to return without deciding. The first Ctrl+C requests cancellation of active work without dropping the Session. Press it again within one second to close the client. `ask --plain`, `read`, redirected output and plain TUI remain non-editor paths.

In interactive CLI chat, the AC welcome mark and suggested commands appear on the opening screen. The **»** editor stays at the bottom. **›** marks a submitted message on a shaded row. When you answer a question, **↪ Re:** quotes that question above your answer. **•** marks an agent reply. Wrapped lines align with the message text. The active reply appears above the editor until the formatted message enters scrollback. Set `NO_COLOR=1` to keep the markers without color. While a task is running, **Esc** dismisses an open menu first. With an empty draft and no menu, search or confirmation open, **Esc** requests cancellation of the displayed run.

Type `/` to filter commands. Use ↑/↓ to select a suggestion and Esc to dismiss the menu. In CLI chat, **Tab** completes the command and **Enter** submits exactly what you typed. In the TUI, **Tab** or **Enter** accepts a suggestion while the menu is open. Press Enter again to submit.

The standalone TUI opens a local draft, not a new saved Session. Its welcome card shows the workspace passed with `-C` (or indicates that no folder is attached), one way to start, and `/sessions` and `/model` after initialization. Narrow terminals stack the two groups. You can type while initialization finishes; opening an existing Session or sending the first message gives the reading area back to the conversation.

In the TUI, press **F3** to browse conversation turns. Use ↑/↓ and Enter to jump, click a turn, or press Esc to close the list. While reading earlier messages, click **↓ Latest**, press **F6** or **Ctrl+End** to resume following the conversation. The button counts new messages while you read. Your draft stays in the editor.

Click a tool summary to inspect a group, an individual call or more lines of output. Use **Tab** / **Shift+Tab** to select a visible summary, **Enter** to toggle it and **Esc** to return to the draft. **Ctrl+O** expands or folds all tool details. Failed calls stay visible. File reads show recorded paths and available `/open` links. Opening a file reads the current version.

The standalone TUI labels replies **Achbit** by default. **F4** opens the reply mascot picker without touching your draft. Preview with ↑/↓, Enter to apply, or Esc to keep the current choice. `/pet` opens the same picker; `/pet feiwan|jiangyuan|ahuang|sixi|huajuan|text` selects directly. This window alone redraws existing, streaming and future replies; it does not change the GUI pet, submit a message or save a global preference. Color terminals show the selected portrait in 6 × 2 cells beside a reply and up to 16 × 6 cells in the picker. Text mode, unsupported color and missing artwork all use the Achbit label. Art adapted from the [Achbit Team sprite sheets](composer-pet-art-license.md). The rotating activity glyph above the input follows the run, not the mascot. Set `ACHBIT_TUI_REDUCED_MOTION=1` for a static working indicator; settled runs do not animate.

CLI chat/TUI use `/sessions`, `/resume <number|full-id>` and `/new`. Numbers refer to the last list in that process. TUI `/reply` answers a decision, `/decision` shows details, `/tool <activity-id>` opens full output and `/error` shows the original error.

During a run, the GUI and TUI show the current model request stage and the number of parallel tool calls when available. Open a [Shell result](conversation-reading.md#folded-shell-results) in the GUI to inspect output as it arrives.

The execution disclosure opens intermediate text/tools and shows measured response-to-settlement duration when available, in both normal and Debug builds. Missing historical timing is not estimated. HTML/Markdown document readers are read-only; ordinary HTML document preview does not run scripts. Self-contained HTML demos are normally delivered directly in the conversation through an explicit `achbit-preview` fence, with source, image export, reload and sidebar actions. An authored design can also expose scene navigation and local quick adjustments. See [interactive previews](interactive-previews.md) for the reference format. Complete applications and live sites use the native browser.

For a [comparison of all files edited in the turn](conversation-reading.md#reviewing-file-changes), choose **View changes** below the answer.

Hover over a linked filename or focus it with the keyboard to see the recorded full path. For a relative path, Achbit asks the Host for the location. Private snapshots and unreachable files keep their recorded label. File-tool arrows open the preview in one step. Edits show changed lines with nearby context; large changes use a bounded preview. Read tools preview the current file, labeled as such. Click the filename in the tool heading or preview header to open it in the right-hand Reader; deleted files open their recorded comparison. Expanding or collapsing keeps the clicked heading in place, and scrolling past a preview's top or bottom continues through the conversation.

For an existing PDF, search for `pdf` and select **PDF Reader** for page text. Pass the supplied PDF path unchanged. Include the indicated workspace for a relative attachment path. A link alone is not a local file: obtain it through an authorized download before reading it. For diagrams, scanned pages or layout, inspect the relevant page visually; a screenshot or empty text layer does not establish the full document’s contents.

## Document output

Mermaid diagrams and Markdown tables can appear directly in replies. The [Frontend Design Skill](../plugins/achbit-frontend-design/SKILL.md) covers pages, components and interactive previews. Apply the target project's existing design first. For an inline component, use the interactive preview contract above.

For HTML/PDF/Markdown creation, consult the document design Skill or the [document delivery guide](document-delivery.md) when you need format or delivery details. Use `document.render` (activate `plugin://documents@builtin` first) with the requested format and workspace destination. PDF content is self-contained Typst source rendered by the bundled Rust renderer; HTML content remains complete HTML, and Markdown content remains Markdown. No Python environment is needed. Renderer errors remain errors, not a different-format delivery.

Archive an existing file with `artifact.prepare`, or register a live URL with `artifact.preview`. Deliver selected results using `artifact.present`, then cite its returned URI. Preparing/registering alone does not deliver; registering a URL does not verify it. Re-prepare edited files and reuse the `deliveryId` for an update. Keep scripts, logs and observation screenshots intermediate unless requested.

## Updates

For installers, automatic updates and the location of user data, see [Installation and user files](../distribution.md). For an individual change, use the matching row:

| What changed? | When will I see it? |
| --- | --- |
| Saved GUI fonts, sizes or colors | Immediately in the GUI. New dedicated TUI windows read the terminal font and code size. Use `/font follow` to reload those two settings in an existing dedicated window on macOS or Windows. |
| Enabled display plugin's installed manifest or compiled entry | The GUI replaces the module. For edits in the source directory, compile TypeScript to the declared JavaScript entry and import it with the plugin's **Update** action. |
| Selected external Skill or CLI plugin content; CLI plugin registration, Skill mounts, MCP configuration or tool plugin enablement | Before the next model request, even in the same run. Already-issued requests, pending approvals and executing calls keep their captured content and bindings. |
| Saved provider profiles, permission defaults or execution environment | The next run captures the settings. Permission revocation is still checked before execution. |
| Conversation model, reasoning effort or subagent settings | The next run in that conversation uses its saved selection. New root conversations copy the last explicitly edited selection; existing conversations and active tasks keep theirs. |
| Packaged GUI resources | Reload the interface: Cmd+Shift+R on macOS, Ctrl+Shift+R elsewhere, or `browser.page` → `refreshInterface`. |
| TUI executable, bundled terminal fonts or native launchers | Update the platform package and reopen the TUI; a GUI reload does not replace it. |
| Packaged Markdown (this manual) | Read the copy in the updated runtime package. Editing a source file does not change the installed guide or a previous read result. |
| Session code or compiled product instructions, including the model's manual index | Rebuild the runtime and restart the Host from the updated copy. A GUI reload is not enough. |
| Kernel or other native executables | Install the corresponding build and restart the affected process. |

`scheduled` means a reload was queued; `needsUser` means unsaved state needs attention. A GUI reload does not replace an existing Host. Finish/cancel affected work before an authorized full update and stop only the intended Host. Debug iteration and standard installation remain separate scopes.

### Build from a source checkout

For packaged installations, use the update path above. To run a source build, use Docker and GNU Make on the host (on Windows, WSL2 with Docker integration). macOS packaging also needs Xcode Command Line Tools, the repository's Rust toolchain, Node.js and [macOS signing](#macos-signing) on the Mac.

From the checkout on the **host**, run `make shell`. It creates or reuses the development container and, on macOS, starts the native build bridge. **Inside the container**, `bash ./build.sh` updates the local runnable product. To build a platform package instead, select one target:

| Target | Command inside the container | Default output directory |
| --- | --- | --- |
| macOS Apple Silicon | `bash ./build.sh --stage package-macos` | `bin/macos-arm64/` |
| Windows x64 | `bash ./build.sh --stage package-windows` | `bin/win64/` |
| Linux, matching the container architecture | `bash ./build.sh --stage package-linux` | `bin/linux-x64/` or `bin/linux-arm64/` |
| [Linux CLI and SSH Host](../distribution.md#linux-cli-and-ssh-host), x64 and ARM64 | Prepare the SDK once with `bash scripts/prepare-linux-cli.sh`, then run `bash ./build.sh --stage package-linux-cli` | Both minimal archives and checksums in `bin/` |

After the build, `exit` the container and open the GUI or terminal launcher on the target OS (for example, `open bin/macos-arm64/Achbit.app` on the Mac). See the [repository build instructions](https://github.com/Achbite/Achbit#build-from-source) for checkout and launch commands. For an isolated Debug package, use [Debug control](debug-control.md).

## macOS signing

Authorized macOS builds use a persistent signer, defaulting to `Achbit Local Development`; `ACHBIT_MACOS_SIGN_IDENTITY` selects another. Initial setup is `bash scripts/setup-macos-signing.sh` on the Mac. The private key stays in that user's keychain; system password/trust prompts require human handling.

A Mac can isolate an existing development identity in a dedicated file-based keychain. Keep the same certificate and private key, grant `/usr/bin/codesign` access and the `apple-tool:,apple:` partition list, and configure `~/Library/Application Support/Achbit-build/macos-signing.json`:

```json
{
  "identity": "<existing certificate SHA-1 fingerprint>",
  "keychain": "/absolute/path/to/development.keychain-db",
  "passwordFile": "/absolute/path/to/development-keychain.password"
}
```

The password file contains one nonempty line, must belong to the current user, and must grant no permissions to group or other users; mode `0600` is recommended. Use a separate random development-keychain password; keep both files outside the checkout and container. Native packaging, Computer Use packaging and UI updates read this host profile at invocation time, unlock that keychain through `security` stdin, and restrict identity lookup and signing to it. `ACHBIT_MACOS_SIGN_IDENTITY` still overrides the profile's identity selector. Missing or invalid configured files, unlock failures and missing identities stop the build; they do not fall back to the login keychain. Without a profile, the existing default-keychain workflow is unchanged. Running setup with a profile validates the configured identity instead of creating another certificate. This isolates signing from login-keychain state; it does not change macOS screen-unlock settings.

Keep signer and bundle identity stable across updates. The Computer Use helper has its own Accessibility/Screen Recording grants. Use its `status` to inspect the actual running helper and permission error; do not reset OS permissions or replace unrelated apps as a generic fix.

## Completion reminders

While the desktop GUI is open, each observed successful task completion plays the selected sound when Achbit is in the background. Foreground playback is controlled by **Settings → General → Play completion sound in foreground** (`gui.completionSound.foreground`), which defaults to off.

Background completions appear as borderless notices stacked upward from the bottom-right of the work area, without taking keyboard focus. The desktop shows up to three at once (fewer on a small screen); additional completions wait in arrival order. Each notice gets its own eight seconds once shown. Clicking its surface opens only that conversation; × or Escape dismisses only that notice. When one leaves, the others move down and the oldest waiting notice enters. The queue belongs to this GUI instance and is not saved on quit. Each notice leads with the conversation title and draws one short checkmark in the current palette’s success color. With reduced motion it shows the finished mark immediately. The supporting line retains the completion status and Session ID; hover a truncated ID to read it in full. The desktop shell passes the main interface’s current appearance when delivering the reminder. Older shells that do not provide appearance use the system light/dark preference. This does not use system notifications or require notification permission. Loading completed history, cancellation and failure do not send success reminders. Closing the GUI stops its reminders. Playback follows the current system output device and volume.

A completion sound can fail even when the popup appears, and a popup can fail even when the sound plays. The workbench names the affected channel and keeps the error detail. If it cannot receive completion events, **Retry** reconnects the listener without resubmitting the task or replaying completed history.

Each conversation keeps up to three temporary notices. The latest warning appears first, or the latest notice if there are no warnings. Select **+N** to see the rest. Each notice can be dismissed and expires after 8 seconds by default. A newly observed completed model handoff (for example “已切换至 …”) uses this layer. Loading history, revisiting a conversation and refreshing a model name do not repeat it. Local success feedback such as saving or importing uses the same default lifetime. Message copy buttons briefly show a checkmark on success. Input and attachment errors and approvals keep their actionable state until resolved or explicitly dismissed.

In the sidebar, choose **… → Copy chat ID** for any chat without opening it. A workbench notice appears above Settings and any update control. It lasts 2 seconds on success or 8 seconds if copying fails.

A queued message left unapplied when its run ends gets one inline recovery offer in its own conversation, not a toast, desktop notification or blocking prompt. The actions stay available on that visit. After you have seen the offer, reopening the conversation or restarting the app leaves only **Unsent message history**, which you can expand to recover the text and attachments to your draft without sending. **×** dismisses only the displayed messages on this device, including after a restart; it does not erase Session history. A later submission is a new message even if its text is identical.

In **Settings → General → Task completion reminders**, preview the sound, choose a WAV (up to 30 seconds / 8 MiB), or restore the default. Preview plays regardless of the foreground preference. The override lives at `<local config directory>/user/local/sounds/completion.wav`; settings displays the exact local path, including in Debug or SSH mode. The GUI reads the file anew for every playback, so replacing it directly takes effect on the next reminder. Invalid replacements and playback errors are reported; they do not silently substitute a different sound.

For exact historical records, pagination and usage queries, see [session query](session-query.md). Earlier installations offered the product and session guides as Skills. Their public instructions now live here. Self-maintenance guidance is provided by local Skills.

## Classic team in one conversation

Open the team map in the collaboration panel to distinguish reporting relationships, permitted questions, delegation and recent orders. A permission edge does not imply delivery. The bus records state and communication. An actionable event wakes its recipient and only the relevant inputs enter the next turn. Routine bookkeeping does not require a model response.

Open Collaboration settings and choose Classic team. Choose a saved team template to import its relationships for this conversation only, or select current members. Review the roles and executors before enabling. The main conversation can plan directly or assign the planning role. Each executor receives the plan with its acceptance criteria. Each review uses a separate context to assess the current delivery, relevant project conventions, code style and verification evidence. The reviewer submits an advisory report only. The task owner reads it with the delivery, decides whether to accept or request changes, and consults the user when needed. The main conversation verifies the order after all required work is signed. Open the task list and conversation bus for progress while the main conversation waits. Changing the preset affects subsequent orders.

New Achbit execution runs have a default budget of three managed subagents, subject to lower configured limits. An additional dispatch goes through the existing one-time capacity approval. Delegated approval uses the configured review model and can return the decision to the user. The external CLI's own subagent mechanism remains separate. Codex and DSH registrations expose an enablement policy. The Host cannot guarantee a numerical limit or one-time approvals inside a vendor CLI.

For direct routing, see [forward one result to a teammate](external-agent-setup.md#forward-one-result-to-a-teammate). Use `projectAssign` with `deliverTo` to forward a successful result as ordinary mail. The framework handles the handoff.

For CLI configuration see [the executor and team setup guide](external-agent-setup.md). Use `collaboration set-classic --input -` for an explicitly authorized change to one conversation.
