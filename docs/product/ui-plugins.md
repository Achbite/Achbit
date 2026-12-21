# Display plugins and UI updates

The IDs `achbit.regions` and `achbit.usage` belong to built-in modules. Give every installed display plugin its own ID, even when providing a replacement in one of the same slots. An older conflicting registration can be disabled or removed in Settings.

Display plugins replace named GUI regions or add supported settings panels. They use published inputs/actions, not the Agent Loop, permission store or arbitrary Session commands. For controlling an existing Debug GUI, use [Debug control](debug-control.md), not a new display plugin.

## Use a plugin

In **Settings → Plugins → All**, choose **Add…** and select a local folder or `achbit-ui.json`. Only load JavaScript intended to run in the application window. The Host copies the artifact into its managed plugin directory and stores that installed path in `workbench.uiPlugins`, independently of tool/Skill activation. The original download is no longer a runtime dependency. See the [installation and update contract](../plugins/README.md#artifacts-and-import).

Use **Update…** in plugin details to install a replacement artifact with the same ID and preserve the enabled state. TypeScript must first be compiled to its declared entry. Watches observe the installed copy; changes to the original development/download directory are not applied automatically. Refresh list reconnects the source watch; Reload in plugin details reloads only that module. Disabling removes its effects and restores built-in presentation. Errors stay visible; none of these actions requires restarting the conversation.

## Manifest and module

```json
{
  "id": "example.message",
  "name": "Plain message",
  "entry": "index.js",
  "slots": ["message.plain"]
}
```

Export `default { apply(context) }` from one standalone browser ES module. Bundle imports/dependencies into it; relative imports from its Blob URL are unsupported. Start effects in `apply` or mounts, not at module top level.

```js
export default {
  apply(context) {
    context.register('message.plain', (container, input, scope) => {
      const text = document.createElement('p');
      container.append(text);
      const update = next => { text.textContent = next.text; };
      update(input);
      return { update, dispose() { text.remove(); } };
    });
  }
};
```

`apply` registers every declared non-theme slot before resolving and may return cleanup. Renderers return `update(input)` and `dispose()`; disposal may be asynchronous. Replacement waits for old cleanup. Use `scope.signal`, `onDispose(fn)`, `addStyle(css)` and `reportError(error)` for owned work. Preserve original errors and release timers/listeners/subscriptions.

## Slots and capabilities

| Slot | Input / responsibility |
| --- | --- |
| `message.plain`, `message.markdown` | Committed text, format, locale, theme |
| `document.html`, `document.markdown`, `document.pdf` | Document Blob, filename, format, locale, theme; Host retains download/dialog |
| `theme` | Owned CSS via `addStyle` |
| `tool.result` | Original activity for required manifest `toolId`; no status rewriting |
| `settings.models.overview` | Public connection/adapter catalog |
| `settings.connection.detail` | Redacted connection; optional manifest `adapterId` |
| `settings.usage.panel` | Current query/report and Session attribution |
| `workbench.layout`, `navigation`, `conversation.header` | Layout, navigation and selected conversation |
| `activity.row`, `activity.summary`, `activity.detail` | Existing activities and disclosure state |
| `composer.layout`, `composer.model`, `composer.attachments`, `composer.actions` | Draft, selection, attachments and send/stop availability |
| `composer.pet` | Selected pet sprite, pose, frame, facing and display preferences |
| `task.panel`, `artifact.panel` | Todo and explicitly delivered resources |
| `reader.layout`, `reader.toolbar`, `reader.tree` | Tabs, controls and actual resource roots |
| `settings.navigation`, `usage.widget` | Settings navigation or current usage display |

Replacement slots have one owner per view. Tool renderers are selected per operation and composer pets by the skin chosen in Appearance. Settings panel contributions compose. Conflicting registrations report an error.

Declare only supported capabilities:

- `usage.read`: `scope.usage.query(query, signal)` for supported usage/settings views.
- `quota.read`: selected-connection quota in `usage.widget`, not login authority.
- `connection.auth`: login/cancel/logout/quota in `settings.connection.detail`, bound to that connection. Secrets never enter plugin inputs; disposal cancels owned login flows.

Use supplied usage totals, pricing and coverage; do not rebuild them from visible rows. [Usage scopes](model-services.md#usage) distinguish Session totals from connection/model costs.

## Workbench actions

Region inputs have `{ kind: 'region', slot, regionNames, data, locale, theme }`. `data` is a read-only view of the current owner. `scope.regions.mount(name, element)` mounts a name from `regionNames` into an element inside the plugin container. Keep mounted children attached; the Host retains their drafts, routing, scroll positions and native pages. Most slots publish `content`; `conversation.header` publishes `heading` and `reader` separately.

Actions are supplied only by the corresponding slot. Use current input IDs and availability fields; actions returning a Promise must be awaited and failures sent to `scope.reportError(error)`.

| Slot | Published data and actions |
| --- | --- |
| `navigation` | `data.kind = 'navigation'`: `projects`, `sessions`, `activeSessionId`, `busy`; `activateSession(sessionId: string): Promise<void>` |
| `conversation.header` | `data.kind = 'conversationHeader'`: `sessionId`, `title`, `project`, `reader: { visible, expanded, treeVisible, canOpen }`; `toggleReader()`, `toggleReaderExpanded()`, `toggleTree()` |
| `composer.layout`, `composer.attachments`, `composer.actions` | `data.kind = 'composer'`: `draft`, `canSend`, `canStop`, `attachments`; `updateDraft(text: string)`, `pickAttachments()`, `addAttachments(files: { path: string, kind: 'file' \| 'directory' }[]): Promise<void>`, `submitDraft(): Promise<void>`, `stopRun(): Promise<void>` |
| `composer.model` | Specialized `input.kind = 'composer.model'`: `profiles`, `connections`, `selectedProfileId`, `reasoningEffort`, `confirmed`, `busy`; `selectModel(profileId: string, effort: LlmReasoningEffort \| null): Promise<void>`. Use an effort supported by the selected profile. |
| `activity.row` | Inspect `data.kind` for `activities` (activities and optional blocks), `providerHosted` (blocks) or `planScope` (plan). Each supplies `expanded` and the action `setExpanded(expanded: boolean)`. |
| `artifact.panel` | Current artifacts and `expanded` with `setExpanded(expanded: boolean)` |
| `reader.layout`, `reader.toolbar` | `data.kind = 'reader'`: `tabs`, `activeId`, `visible`, `expanded`, `treeVisible`; `selectReaderTab(tabId: string)`, `toggleReaderExpanded()`, `toggleTree()` |
| `reader.tree` | `data.kind = 'resourceTree'`: `items`, `filter`, `showRuntime`, `selectedId`, `watchError`, `visible`; `setTreeFilter(filter: string)`, `setTreeRuntimeVisible(visible: boolean)`, `setTreeItemExpanded(itemId: string, expanded: boolean)`, `openTreeItem(itemId: string)`, `openTreeItemMenu(itemId: string)` |
| `settings.navigation` | `data.kind = 'settingsNavigation'`: `pages`, `activePage`, `searchQuery`; `selectSettingsPage(pageId: string)`, `setSettingsSearch(query: string)` |

Tree items contain `{ id, parentId?, name, kind, depth, expanded, selected, error? }`, where `kind` is `directory`, `file` or `unavailable`. IDs are opaque: expand directories, open files and retain errors on unavailable entries. Filtering matches already loaded items. Actions without an indicated return value return `void`.

For example, set the manifest's `slots` to `["conversation.header"]` and use this standalone module to replace the title while preserving the Host's Reader controls:

```js
export default {
  apply(context) {
    context.register('conversation.header', (container, input, scope) => {
      container.style.display = 'contents';
      const heading = document.createElement('strong');
      container.append(heading);
      scope.regions.mount('reader', container);
      const update = next => { heading.textContent = next.data.title; };
      update(input);
      return { update, dispose() { heading.remove(); } };
    });
  }
};
```

## Composer pets

In Settings → Appearance, choose a pet under Desktop pet (Composer pet in the browser). The default is Off. **Pet size** starts at 100% and adjusts in 5% steps from 75% to 200%. Right-click the pet to switch skins, turn it off, put it to sleep or wake it up. The menu and Appearance save the same setting.

In the desktop app, a built-in pet floats in its own transparent window until you turn it off or quit Achbit. Drag it by the body and release to park it. The pet remembers its relative position within the display work area. Tap its head for a heart, its body for a wave or its feet for a hop. Double-click to play ball or press and hold for a scratch. Typing makes a built-in octopus alternate its arms on a small keyboard.

On **macOS or Windows**, hover over a built-in floating pet and select the pencil (**Message**) to start a separate chat. This requires a ready local Host and an enabled default model. Your current conversation and draft stay in place.

- Press **Enter** (Return on macOS) to send. Use **Shift+Enter** for a new line. **Alt+Enter** on Windows and **Option+Return** on macOS also insert a new line.
- Press **Esc** or click away to collapse the editor. Choose **Resume** to continue the unsent draft. A failed submission also keeps it.
- After acceptance, **View chat** opens the new conversation. The reply may still be in progress. After 15 seconds a message still awaiting confirmation stays pending. You can collapse the editor while it waits. A delayed acceptance opens the same chat through **View chat**. If the workbench never claimed the message, the draft becomes editable again.

The toolbar bell counts running, waiting and finishing chats across the workbench. Select the middle toolbar button to see short chat titles grouped by status. Chats awaiting a reply or approval come first. Within a group, matching titles show the project name when available, then a short ID if needed. Choose a title to bring Achbit forward and open the chat.

Select the bell to pin the first active chat's title and status. Moving away hides just the toolbar. Hover over the pet again and select the chevron to hide the card, or select the card to open that chat. The preview stays visible while you write. It closes when you dismiss the panel, the chat ends or a different chat takes priority. Chat titles, counts and navigation targets stay in native controls. On desktop systems without this toolbar, right-click the pet and choose **Active chats** to reach the same list.

Plugin pets and the browser version stay on the composer rim. Click the narrow strip just above the composer to call the pet to the column marked by the pixel arrow. The strip preserves draft focus and selection and remembers the relative horizontal position separately. Install a skin folder under Settings → Plugins and enable it there. Multiple skins can be enabled together. Appearance remembers the selected manifest ID. Disabling or removing that plugin hides the pet and enabling the same ID restores it.

Declare `"slots": ["composer.pet"]` in `achbit-ui.json`. This view receives `kind: 'composer.pet'`, `pose`, zero-based `frame`, `facing` (`left` or `right`), `reducedMotion`, `locale` and `theme`. Plugin skins have a 48 × 40 CSS pixel box. The three built-in dogs use that size. The two built-in octopuses display at 60 × 50 CSS pixels. Both have dedicated typing, working and waiting artwork. The optional `activity` field identifies a continuous session animation. During work (`running` or `releasing`) the host sends `activity: 'working'` with `pose: 'alert'` and frames 0–1. While waiting it sends `activity: 'waiting'` with `pose: 'look'` and frames 1–2. Existing skins can use their ordinary pose frames.

The host positions the view on the rim, handles the mouse, draws the ball and adds floating pixel Zs during sleep. Reduced motion uses a fixed pose and stationary Zs. A view only needs to paint and release its own resources.

| Pose | Trigger | Frame indices |
| --- | --- | --- |
| `rest`, `alert`, `happy` | Idle, typing in the composer, single click to greet | 0–1 |
| `look`, `scratch`, `travel`, `play` | Move the pointer near the pet, hold the primary button, click the strip above the composer, double-click the pet | 0–2 |
| `sleep` | After nine seconds at rest following the last action or finished run, or choose Put to sleep in an idle conversation | 0–1 |

Starting work wakes a sleeping pet. Work and waiting stay active throughout gaps between updates. Mouse gestures briefly take over, then return to the current session state. Typing leaves travel, scratching and catching the ball free to finish. An active composition keeps the typing pose awake. The sleep menu action becomes available again after the run ends.

The source checkout includes an installable Feiwan skin in `examples/plugins/composer-pet`. Install the folder in Settings → Plugins, then select **绯丸 · 插件示例** in Appearance. Its standalone module contains transparent base, interaction and typing sheets. The sprite sheets and animation frames of the five built-in pets may be shared and adapted under CC BY-NC 4.0. See the terms for official in-app use and commercial reuse. [Pet artwork license](composer-pet-art-license.md) To make a new pet, give the manifest its own ID and name, replace the sheets, and map the incoming pose and frame to your artwork in `update(input)`.

## Preview surfaces

- Reader collapse retains tabs; closing a browser tab closes the page. Closing Subagents only closes its view, not the task.
- The tree menu supports right-click/Shift+F10: preview, copy name/relative/absolute path, reveal, open in VS Code, add a draft reference. `openTreeItemMenu(itemId)` opens that same menu. Path/reference actions do not depend on preview loading, grant access or send a message.
- Resource watches are shared per Session, including hidden tabs. An unavailable resource does not fail unrelated subscriptions; Reload restarts failed watch/read work.
- Pure-image thumbnails use the image rectangle; HTML thumbnails have a separate height bound. Thumbnail presentation does not resize or scroll the operating WebView.
- Browser DOM operations need the originating GUI. Native viewport capture is supported on macOS/Windows, not Linux. Desktop control separately needs its available native helper and permissions.
- Browser Annotate adds selected element/region evidence and a comment to the draft; it does not send automatically. Frame contents can use region selection. Annotations include marked captures on macOS; other platforms retain selection metadata.

Plugin details include a labeled component preview. It demonstrates rendering, not real Provider or installed-product acceptance. For application resource reloads and core process restarts, see [update timing](operations.md#updates).
