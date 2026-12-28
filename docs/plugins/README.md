# Plugin development

[Product operations](../product/operations.md#settings-and-extensions) · [Signed native plugins and desktop preinstalls](pdf-reader-pilot.md)

[Boundaries](#boundaries) · [Artifacts and import](#artifacts-and-import) · [Discovery](#discovery) · [CLI tools](#cli-tools) · [Hosted services](#hosted-services) · [UI and Skills](#ui-and-skills) · [Provider files and conversations](#provider-files-and-conversations)

This guide specifies the existing extension contracts. Examples are protocol templates, not additions to the built-in plugin catalog. An extension that fits one of these contracts is distributed as its own files and imported through Settings; it does not require a new Host interface, model registration or changes to the Agent Loop.

## Boundaries

| Owner | Responsibility |
| --- | --- |
| Session | The single Agent Loop, context assembly, Provider calls, cancellation, journal and semantic projection. |
| Kernel | Available tool bindings, effects, permissions, execution results and attempt-owned resources. |
| Host | Discovering artifacts, storing settings/secrets, owning service processes and transporting events. |
| Plugin | Its declared operation or service implementation and cleanup of its own resources. |
| UI | Rendering shared facts and collecting user input. |

Task composition selects the callable tools before the model request. A read-only task receives its reading task and read tools. Unavailable optional capabilities contribute neither callable bindings nor lists of disabled framework features. Guidance about delegation is included only when delegation is part of the task's capabilities. This is context assembly; tool execution still checks the relevant permission boundary.

Managed Shell activity, containers and plugin activation have their own resource owners. Completion reaches Session through events; the parent model need not repeatedly ask whether a child has finished. Closing a Reader releases its subscription, not the child task. Removing an optional capability must leave the core Loop and remaining tools usable.

## Marketplace

Open **Settings → Plugins → Marketplace**. Choose a type and select one or more topic labels. Each result matches every selected label. Search by name, author, description, type or topic in English or Simplified Chinese. Clear filters restores all results and focuses search. Each row shows what the plugin does and the action available. Its details link to the fixed source revision, the author's license and any verification record. Publisher verification and installation verification have different scopes. An installation record names the tested version and platform.

The Linux ARM64 desktop preinstalls PDF Reader, arXiv, Documents and GitHub. The official marketplace groups compatible signed releases by plugin when available. Use **Update** to select a newer version, **Restore preinstalled version** to return to the application copy, or **Roll back** to switch to a retained user-installed version. Changing a version preserves the enabled setting.

For ordinary plugins, **Install & enable** downloads the selected ZIP on the connected Host. The Host compares the package digest and manifest identity with the directory entry before applying the same installation process used for local packages. **Manage** takes you to installed plugins to disable, update or remove a registration. Existing registrations with the same kind and manifest ID keep their installed copy.

**Download from author** opens the version-specific distribution in your browser. For listings that provide only an author download, save the package and use **All → Add…**. Authors submit a bilingual Markdown entry with a description, source, license and asset link in the appropriate directory category. For direct installation, include the ZIP SHA-256 and the manifest ID reported by Achbit. The directory generates the category tables and the machine-readable index from those pages. [Plugin contribution guide](https://github.com/Achbite/achbit-plugins/blob/main/CONTRIBUTING.md)

The desktop requests `GET /api/host/plugins/v2/market/catalog` from the connected Host. One response contains the Host target and directory revision, ordinary entries with source and verification details, and supported native registrations with the eligible versions, sizes and digests. Switching tags, typing or paging filters that snapshot locally. Topic counts refer to matching listings before pagination. The row shows the publisher and installed native version, or the selected version for a new installation. Approval still identifies the target and package. If the selected package is withdrawn, choose again.

An older Host without this endpoint uses the original public index and, when supported, its separate native version list. Untagged plugins remain visible without a topic filter. Failed signature checks, network errors and access failures do not switch sources. For ordinary installations the Host rechecks the selected identity, version and digest against the public directory. Native packages retain the signed release and approval process.

### Search the Achbit marketplace by tag

A directory such as `plugins/guidance/` determines the installation kind. A listing can also reference several topic IDs from the marketplace vocabulary. A tag has `id`, `name` and `nameZhCN`. Its titles are for display and text matching. Use its stable ID to filter across kinds.

```sh
achbit-cli plugins search --market
achbit-cli plugins search --tag examples
achbit-cli plugins search --kind cli --tag reading --tag research --limit 10
achbit-cli plugins search --query "文本"
```

The connected Host accepts the same read-only query at `POST /api/host/plugins/v2/market/search`. The following request selects CLI tools tagged with both topics.

```json
{"kind":"cli","tags":["reading","research"],"offset":0,"limit":10}
```

- Every option is optional. Use `cli`, `service`, `ui` or `guidance` for `kind`. Each word in `query` must match the listing ID, name, author, a description or a tag ID or title, ignoring case. The query accepts up to 240 characters.
- Supply up to 12 distinct lowercase tag IDs of up to 32 ASCII characters, starting with a letter. Use letters and digits with single hyphens between groups. Unknown IDs match nothing. Older entries without tags remain in unfiltered and text searches.
- The response contains `plugins` in catalog order, `total` and bilingual `tags` with counts over the complete match set before pagination. `limit` defaults to 20 and accepts 1–100. For each following page repeat the filters, send `nextOffset` as `offset` and pass back the opaque `revision`. Stop when `nextOffset` is null. If the directory changes, restart at the first page. For the CLI use `--offset` and `--revision`.
- The Host reads its fixed public v1 directory when signed distribution is absent. A signed Host reads the v2 superset, verifies it and applies withdrawals. It never switches to v1 after a signed lookup fails. Only a recognized native entry in v2 receives a Host registration ID. Its version is the latest eligible version for this Host, or null if none is compatible. Public and ordinary entries expose no native registration or installation authority.
- This explicit search fetches metadata only. The Agent's `plugin.search` still checks available capabilities locally before offering a permission card. Neither labels nor directory text can request a download, enable a plugin or change execution permissions. Existing `plugins search pdf` and `plugins search arxiv` keep their version-list output.

### Review an external plugin for local adaptation

Choose a **Directory** in **Settings → Plugins → Marketplace**. The default Achbit catalog contains listings reviewed by its maintainers. Installation evidence, when available, describes a particular version and platform. External directories are separate. Even if they copy the Achbit catalog format, they cannot enable an installation action.

| Directory | What Achbit reads |
| --- | --- |
| Public GitHub repository | Enter `owner/repo`, a repository URL, or a GitHub file URL such as `https://github.com/anthropics/claude-plugins-official/blob/main/.claude-plugin/marketplace.json`. A repository lookup checks `plugins.json`, `.claude-plugin/marketplace.json`, `.agents/plugins/marketplace.json`, `marketplace.json`, then `package.json`. Only HTTP 404 advances the lookup. A file link selects just that file. Use a commit link for a reproducible review. |
| Pi · npm | Search the npm registry for packages with the [Pi gallery keyword](https://github.com/earendil-works/pi/blob/main/packages/coding-agent/docs/packages.md) `pi-package`. |
| DeepSeek Harness · GitHub | Search public repositories using the [DeepSeek Harness community topic](https://github.com/deepseek-ai/deepseek-harness#community-and-support) `dsh-plugin`. [GitHub search](https://docs.github.com/en/rest/search/search) limits results to 1,000 per query. Refine your search for more specific results. |

GitHub catalogs use a JSON `plugins` array with a unique identifier or package name per entry. For a single package, link its `package.json` with a `pi` object, the `pi-package` keyword or a `dsh.bundle` object. Private repositories, executable catalogs, arbitrary URLs and slash-containing branch names are unsupported. External requests go directly to the public API without credentials. Catalog responses are limited to 2 MiB with a six-second timeout. Public API rate limits apply. Changing directories discards the previous external query.

Choose **Download and inspect** on an external entry with a supported source. Achbit resolves GitHub paths at a fixed commit and checks the package name, version and SHA-512 digest of npm downloads. It reads up to 32 text files (500 KiB total) without installing dependencies or executing scripts. A partial snapshot can omit files or binary assets. Inspect the original before relying on it.

- A standalone `SKILL.md` can be exported for review and imported through **Add…**. Check the instructions and referenced files. Preserve attribution and license notices. An absent license does not establish permission to redistribute.
- Pi prompts and themes may need conversion. Pi extensions and DeepSeek Harness Cordis patches use different runtime interfaces. A mixed package may still contain reusable Skills. The structural check offers guidance only.
- **Adapt with AI…** opens an editable draft. Sending it creates a separate conversation with your configured model. A downloaded snapshot becomes a text attachment in that conversation. Without one the draft contains only the listing details. For local-only processing, select a local model before sending. A remote provider may receive source content. Review the implementation and permissions before importing an adapted package.

## Artifacts and import

Prepare a plugin directory containing its manifest and runtime files. In **Settings → Plugins → All → Add…**, select a ZIP, the directory or the exact manifest file. Inspection reads metadata and validates the entry; it does not execute plugin code. A directory with multiple recognized manifests requires choosing the specific file. You may also select a ZIP directly for installation or update. A ZIP contains one plugin with its manifest at the archive root or inside one enclosing directory. The Host extracts it temporarily, validates the same manifest/entry contract, then installs its own copy; preview/cancel/failure leaves no extracted installation. ZIPs support stored/Deflate entries, up to 512 MiB unpacked, with regular files/directories only. Ambiguous manifests, invalid entries and extraction errors remain explicit failures.

| Kind | Recognized file | Saved setting | Activation |
| --- | --- | --- | --- |
| CLI tool | `achbit-tool.json` | `plugins.sources` | Selected tool contributions are activated for a task; each call runs a process. |
| Hosted service | `achbit-service.json` | `plugins.services` | Enabling starts the owned process; disabling/removing stops it. |
| Display | `achbit-ui.json` | `workbench.uiPlugins` | Enabling applies the module to its declared slots. |
| Skill | `SKILL.md` | `skills.mounts` | Guidance is selected/read for a task. |
| External MCP | Configure the server in Settings | `mcp.servers` | Existing MCP discovery and activation. No new Achbit manifest is needed. |

After installation is confirmed, the Host copies the artifact into `plugins/packages/<installation-id>` under its own data directory, validates that copy, then saves the installed path. Moving or deleting the downloaded/extracted source no longer affects the installation or makes the plugin built-in. MCP connections retain their existing configuration; remote servers are not copied.

Choose **Update…** in plugin details and select an artifact with the same kind and plugin ID. The Host prepares a new copy, then replaces the installed path while preserving the enabled setting. Services stop the old process and start the replacement with the same `stateDirectory`. Previous artifacts remain available to active tasks that may still reference them. Copy/validation failures do not switch the registration; startup failures remain visible and require an explicit re-enable after correction. Updating an existing direct-path registration converts it into a managed copy. Removing a registration does not delete plugin data or sign-in information.

In a Session, ask Achbit to diagnose and repair the installed plugin. With Host access, it can use the same CLI as Settings to read the reported error, edit a workspace copy, inspect it, and update the existing registration. A CLI tool or service keeps its registered ID. For a display plugin whose entry or slot no longer loads, its original manifest must still identify the plugin. Verify the repair by repeating the failed tool call or opening the affected UI view.

JSON manifests may declare an optional `files` array, for example `"files": ["entry.mjs", "public", "vendor"]`. Each entry is a relative file/directory inside the artifact; globs, absolute paths and `..` are unsupported. The selected manifest is included automatically. If omitted, the complete artifact directory is copied. `SKILL.md` is copied with its sibling support resources. Distribute a clean directory or declare the runtime resources explicitly to exclude accounts, development caches and test data. The CLI single-file execution contract is unchanged.

A logical plugin ID identifies the plugin, not an installation, process, tool attempt or conversation. An update does not authorize new effects. A different ID or kind is installed as a separate plugin.

Package the manifest, compiled entry and required assets/dependencies. Keep login data, API keys, state directories, runtime logs and test conversations outside the distributable. For a service restricted to experiments, set `debugOnly: true`; normal builds will reject activation. Do not add experimental plugins to the built-in catalog or normal package.

## Agent development and management

The current Host CLI exposes `plugins list`, `plugins status [id|installed-path]`, `plugins inspect <path>`, `plugins install <path>`, `plugins update <id|installed-path> <path>`, and `plugins enable|disable|remove <id|installed-path>`. Paths may name a directory, manifest or ZIP. `--host-data-dir <data-directory>` targets an already running Host, including a separate Debug instance. GUI and CLI share installation and management operations. Submit CLI calls through Host Shell with `requestHostPermission` and a specific reason, including read-only `plugins status`; the current permission policy handles authorization.

`plugins capabilities` lists supported kinds, UI slots and development resources. `plugins guide plugins|ui` returns the selected current guide. `plugins template cli|service|ui|guidance` returns a map of workspace filenames and source text. These are read-only discovery operations; templates are not installed automatically and do not extend the built-in catalog.

Management replies distinguish saved registration from `application`. Service status and startup errors come from its process owner. UI `scope: windowModule` reports modules from currently connected windows, not rendered pixels; disconnect removes that window's report. An absent/loading report is `client-pending`, not successful activation. `available` for a CLI plugin or Skill means it can be discovered, not that the task has selected or executed it.

Tool/Skill/MCP registrations refresh between model requests in the same run. `plugin.search` sees the new directory, and `plugin.activate` selects a relevant capability. Updates or removals affect subsequent requests; already-dispatched calls keep their binding through settlement. Provider, execution environment and other run defaults remain frozen. Configuration writes to these registration keys report `activation: nextRequest`; other settings retain their documented activation scope.

Stable tool guidance belongs to its callable declaration. On-demand Skill entry paths and product resources join the originating user message or tool result and remain frozen in the sent history, so reading a Skill does not rewrite core declarations. Existing wire names and declaration order remain stable when a new plugin is added, and unchanged registrations reuse the prepared view. Disabled or removed tools are withdrawn instead of being kept merely for caching. Actual schema changes may affect Provider cache reuse; no fixed hit rate is promised. After compaction, Achbit restores applicable Skill references from recorded discoveries before the conversation summary. Open an entry when the task calls for its guidance.

Compile plugin sources, update their managed installation in the intended Debug instance, observe the capability, then package the plugin files. The original source directory is not the installed watch target. Only changes to compiled Achbit interfaces require an application rebuild.

## Discovery

Use a matching callable tool directly. Otherwise start with one distinctive operation, format or service keyword. Each extra term must match. On an empty first page, a query with three to eight distinct words may also return a single related local candidate missing one word. This hint is separate from matches and never authorizes setup. A summary can omit supported operations. Activate a relevant result by its exact URI to see the current tools or Skill entry. An official setup offer can accompany incidental text matches. When needed, use the offered tool with its registration ID once. The normal permission card handles consent and the Session prepares the plugin on success.

Use the names and parameters in the current model request. A single newly callable tool with a small closed input schema can also show its field names in the activation result. For simple closed extension schemas the Session rejects unknown top-level fields and numeric values outside declared top-level bounds before dispatch. It never silently clamps arguments. The feedback identifies the field and points to valid parameters. Open and dynamic schemas retain their existing validation path. Execution and permission checks still apply to corrected calls.

`name` identifies an extension to the user; `description` briefly explains its reusable capability and appropriate use. A tool's description explains its operation, inputs and meaningful constraints. Keep descriptions task-independent: no benchmark questions, sample expected answers, enabled/disabled inventories, login state or framework startup instructions. Lifecycle status belongs to Host/UI state. Detailed methods belong in a Skill or documentation.

`plugin.search` discovers the available tool/Skill catalog without starting processes. For file-backed Skills, keywords match the URI, name and short description. Bundled design and authoring Skills also match curated English and Chinese terms such as `tooltip`, `toast`, `游标分页` and `singleflight`. Settings and the composer translate built-in labels for each window independently. Use the URI for identity, including when an installed copy has the same display name. Custom plugin text stays as supplied by the author. Other tools match their declared capability text. Omit the query to browse. `plugin.activate` takes exact URIs. One activation can accompany ordinary Kernel calls already offered in the same request; it waits for their foreground results (including approvals), not the lifetime of a returned background job. These calls keep their original bindings and permissions. Activation failure does not invalidate a completed sibling, and new tool names are callable only on subsequent requests. Within the same conversation, subsequent Loops inherit the last active plugins and merge new explicit selections. Disabled or removed inherited plugins withdraw against the current catalog; an unavailable new explicit selection still reports its error. Each Loop prepares fresh bindings under its current permissions and releases its own runtime resources. Discovery, user enablement, conversation activation and execution permission are separate actions. Activation is not installation, permission approval or model registration. UI/service plugins are managed by their user settings; starting a service does not automatically publish model-callable tools.

An external MCP registration keeps the same URI for its exact configured ID. Lowercase canonical IDs retain their original URI. Other spellings receive a stable encoded identity. To continue an older selection, Session uses the raw MCP ID recorded in its snapshot; a removed registration withdraws even when a similarly spelled registration is available.

For local CLI tools, the catalog URI is `plugin://<id>@cli`. The manifest's tool names become `<id>.<name>` in Achbit. Different registrations can share a display name. When selected tools advertise the same name, the catalog gives the affected tool a stable suffix and keeps its original local name for execution. Reuse the URI and schema returned by discovery rather than constructing instance IDs or guessing arguments.

## CLI tools

`achbit-tool.json` describes a single-file executable bundle:

```json
{
  "id": "plugin-id",
  "name": "Plugin name",
  "description": "Describe the reusable capability and when to use it.",
  "command": "node",
  "entry": "entry.mjs",
  "args": [],
  "tools": [{
    "name": "operation",
    "description": "Describe this operation and its input contract.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
  }]
}
```

- `id` and tool names are nonempty ASCII letters/digits, `.`, `_` or `-`; names are unique within the manifest.
- `name`, `description`, `command`, `entry` and a nonempty `tools` array are required. `args` defaults to `[]`. Omitted `inputSchema` defaults to `{"type":"object"}`; when supplied it must be an object.
- `entry` is one filename in the plugin directory, not a nested path. Bundle dependencies into this file; it is captured and copied into the execution attempt's archive. Its size must be between 1 byte and 4 MiB. The UTF-8 JSON manifest is limited to 64 KiB.
- Invocation is `command <archived-entry> ...args`, without a shell. `command` must resolve in the Host process environment or be an absolute executable path. The CLI contract does not install dependencies or promise bundled interpreters. Hosted Node services use the separate contract below.
- Working directory is the bound workspace when present. Do not resolve assets relative to the original source directory: execution uses the captured single-file bundle.

One invocation reads one JSON value from stdin until EOF:

```json
{"name":"operation","arguments":{},"context":{"achbit":{"outputDirectory":"/absolute/attempt-output"}}}
```

`name` and `arguments` are the operation's input. `context` is Host-supplied execution metadata; `context.achbit.outputDirectory`, when present, is the attempt's output location. `achbit` is the existing wire key. It is not a system instruction or model message.

Write exactly one JSON result to stdout and exit. Return structured failure as `{"error":{"code":"operation_failed","message":"Concrete cause"}}`; nonzero exit, invalid JSON, cancellation and timeout are also failures. Use stderr for diagnostics. Current limits are 60 seconds, 4 MiB stdout and 64 KiB stderr. The Host owns and terminates the process tree. Do not leave a background service behind a tool call; use a hosted service for that lifetime.

Artifact registration/delivery is owned by Kernel/Session. A path printed in tool output is not automatically an archived artifact or a final delivery. Use existing resource contracts for that purpose; preserve original failure results.

## Hosted services

`achbit-service.json` is a Node service artifact. Dependencies may remain alongside the entry because the service runs in its own source directory using Achbit's resolved Node runtime.

```json
{
  "schema": "achbit.service-plugin.v1",
  "id": "plugin-id",
  "name": "Plugin name",
  "description": "Describe the service capability and its endpoint protocol.",
  "entry": "entry.mjs",
  "args": [],
  "debugOnly": false
}
```

All fields except `args`, `debugOnly` and `files` are required. The first two default to `[]` and `false`; `files` follows the copy rules above. Unknown fields are rejected. ID length is 1–128 ASCII characters, starts with a letter/digit, and otherwise permits letters/digits, `.`, `_`, `-`. The manifest is at most 64 KiB. `entry` must resolve to an existing file inside the plugin directory; relative subdirectories are supported.

The Host starts `node <entry> ...args` and writes one newline-terminated initialization object to stdin:

```json
{"protocol":"achbit.service-plugin.v1","stateDirectory":"/absolute/host-owned/plugin-state"}
```

After successfully binding its endpoint, the service writes one newline-terminated ready object to stdout within 10 seconds:

```json
{"protocol":"achbit.service-plugin.v1","baseUrl":"http://127.0.0.1:17632/v1","pageUrl":"http://127.0.0.1:17632"}
```

`pageUrl` is optional. The URLs require HTTP, `127.0.0.1`, and an explicit port, without credentials, query or fragment. They may include a path. The ready line is limited to 64 KiB; stdout is reserved for the handshake, and diagnostics go to stderr (`runtime.log` under the supplied state directory). Never include credentials in the handshake or a URL.

EOF on stdin means the Host is stopping the service. Stop accepting work, cancel in-flight requests, close listeners and child resources, then exit promptly. Disable, removal, source replacement and Host shutdown use this owner-controlled path. The Host gives graceful shutdown one second, then terminates the owned process tree. Unexpected exit clears published endpoints, preserves a failure and notifies subscribers; reading the plugin list is not required to notice the exit. There is no implicit restart loop. Re-enable explicitly after resolving the failure.

Persistent service data belongs in `stateDirectory`. Stopping/restarting the process preserves this directory; removing registration does not imply logout or deletion of credentials. The plugin owns login/logout and first-use onboarding: it may open its own login browser when no saved credentials exist and reuse an existing login otherwise. The Host does not read third-party account credentials or mix them into artifacts. Source files and transient process IDs are not persistence stores.

The endpoint's application protocol belongs to the plugin. A service offering a compatible LLM API can be entered in the existing model connection settings, just like any local endpoint. Hosting it does not change the Agent Loop or register a new model type. API authentication remains separate from the lifecycle handshake.

## UI and Skills

UI plugins export `default { apply(context) }` from one standalone browser ES module, declare supported slots in `achbit-ui.json`, and register renderers with `context.register`. Renderers consume published inputs/actions and return `update`/`dispose`; `apply` may return cleanup. Use scoped disposal and cancellation for listeners, styles, subscriptions and work. Replacement waits for cleanup and restores built-in presentation on disable. See the complete [UI slot, capability and action contract](../product/ui-plugins.md).

Skills use a `SKILL.md` with `name` and `description` front matter and Markdown guidance. Put supporting assets and references in the same package, use relative links, and keep operating instructions scoped to the capability. A Skill is guidance, not an executable service, permission grant or second Loop. Prefer the project’s `.agents/skills/` convention; `.achbit/skills/` is a project fallback. User Skills live under `<config_dir>/user/local/skills/`. Use `skills.mounts` for an explicit registration. Each mounted entry has a URI derived from the mount ID and its relative path. Adding or removing another entry preserves this URI. A previous ordinal-based selection continues when its saved entry can be identified uniquely. For management, `plugins list` returns a type-qualified `registrationId` that distinguishes same-named installs. For a file-backed Skill selected at run start, the user message includes its entry path if the run’s prepared tools include a callable core `fs.read`, `bash` or `powershell`. A `plugin.activate` result lists `skillEntries` under the same condition, using the tools prepared for that activation. When the request declares the prepared core file reader, each entry includes its provider alias in `readTool`. Replay preserves the original entry. A location is not permission to read. While reading history during a model handoff, only `session.read` is declared. A request with no workspace bindings declares neither `fs.read` nor a workspace Shell, even when the path is present. Even without a project directory, the Host normally binds a session working directory. Use a reader actually declared in the current request, under its existing permissions; resolve links relative to the entry. Kernel prepares the selected Skill’s resource directory as a read root, not a grant of general file access or Host execution. Use `skill.read` for read-only references such as `achbit-documents` when listed in its schema. File-backed Skills retain their file entry, including those shipped with the app.

MCP integrations use `mcp.servers` and the existing transport. Give the server a capability description for discovery; keep tool schemas/results in MCP. A local CLI manifest, MCP server and hosted service are different execution lifetimes, not aliases for one another.

## Provider files and conversations

These rules apply only to a plugin exposing a compatible model endpoint:

- Declare supported image/file input in the existing model profile. `fileInputMediaTypes` controls native file transport; it does not assert that every document will be parsed accurately.
- Images use `image_url`; original documents use a `file` content part with `filename` and `file_data` (a data URL) in chat-completion requests. Preserve bytes and media type. An unsupported provider returns an error. Host transport must not silently convert a document into text or an image.
- Chat Completions transport supplies `X-Achbit-Session-Id` and `X-Achbit-Request-Purpose` headers for conversation-associated requests. They are transport metadata, not model context. A plugin can use them to own remote-chat mapping and continuation cursors without changing the Loop.
- Reuse a remote conversation only when the retained client history matches a confirmed checkpoint; send only the appended messages/attachments. History edits, compaction or a new Session can require a new remote conversation. Keep account and request purpose separate. Auxiliary title requests (`conversationTitle`) must not advance the main conversation. If unsupported, return an explicit error; the Host retains its initial message-derived title and records that failure.
- A provider adapter must propagate cancellation and preserve upstream errors. Unknown completion after cancellation/failure is not a confirmed cursor. Do not silently replay requests as successful continuations.

Native upload and local document operations are distinct. Local PDF reading/export uses its own plugin tools; Documents PDF export takes Typst source and uses Rust Typst, while HTML/Markdown keep their respective source formats. See [document output](../product/operations.md#document-output). Website parsing accuracy is an upstream result, not proof of transport correctness.
