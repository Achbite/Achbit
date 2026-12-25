# Opening a saved conversation

The desktop reads the selected Session’s ordered timeline in one request. For archived Sessions it also receives the latest individual context-window measurement and the matching partition estimates from the same replay. The same ordered timeline supplies messages, navigation targets, current run controls, model binding and the parent panel’s tasks and outputs. Reading up or down and selecting a distant message operate on this local document. The saved row and its viewport offset belong to the Session’s catalog identity. Opening without a bookmark follows the latest message.

The six most recently visited Sessions retain their desktop reading views in memory. Returning to a settled conversation can present its cached history immediately. Journal changes, a lost Host observation or a replacement Session invalidate the affected cache. A visited history keeps its mounted reading surface alongside that cached projection. Switching back reuses decoded images, expanded content and interactive preview frames. Leaving the cache releases the surface and its resources. A live conversation reconciles against its current snapshot while the visible conversation stays mounted. An ordinary idle send appears in the transcript immediately, even while its first Session is being created. This local row has no journal sequence or message actions. A committed user message from the same Session takes its place by `commandId`; matching text alone is never sufficient. The authenticated command receipt releases the composer, independently of the display read. During a run, supplements appear in the actual queue and enter history only when consumed. Rejection restores the submitted draft or keeps it separately if the user has already typed something else. A display read failure after acceptance is not a failed send.

While preparing a cold conversation, the desktop shows loading until it has the selected projection and model information. Image attachments already occupy their ordered slots. Visible thumbnails and file details load separately. Child outputs with information still outstanding show a loading status in the output panel. Actual read failures retain their source error.

A green dot beside a chat means its latest run finished successfully and this desktop has no matching read marker. Open the chat in a visible window to clear the dot. The floating chat in a full-screen preview counts while open. A minimized chat or one covered by Settings or the collaboration panel in a narrow window stays unread. Local and SSH connections keep separate markers. The dot can reappear if local storage is unavailable or cleared.

## Search, branch and annotate

Use the magnifying glass next to **New chat** to find your own earlier requests. Select a result to open the source. The desktop search is a user action. The model sees a narrower scope described in [Session query](session-query.md). Review the history button beside an answer to inspect sources the Agent actually opened.

Use **Branch into a new chat** beside a completed answer to keep the visible conversation through that reply. Later turns, running jobs, prior compaction summaries and permission decisions stay with the source. The new chat has its own work directory. Project files still refer to the same project. Retained input copies and published files are independent of deleting the parent. The branch cannot automatically discover later answers through its ancestors or sibling branches. In CLI and TUI, use `/branch` after the last completed reply or supply the message ID.

Select text within one message or a file preview, right-click, then choose **Annotate selection**. The passage stays highlighted while the menu and comment bubble are open. Type a comment and use the arrow or **Cmd+Enter** (macOS) or **Ctrl+Enter** (Windows and Linux) to add it to your draft. **Cancel** or **Esc** clears the temporary highlight and discards that unsaved comment. For a browser annotation, the bubble appears beside the selected element or region. Open the annotation count in the composer to edit or remove individual comments in the order you added them. Sending attaches the passage, source identifier and comment as a read-only input for the Agent. A preview annotation does not edit the file.

## Opening links and finding files

When you expand Files & preview to fill the workspace, the main chat opens in a floating window. Use the minus button to minimize it and the chat icon to reopen it. Achbit remembers the chat and input expansion choices separately for each conversation in the current window. A new approval request can bring the chat back without changing your preference.

An HTTP or HTTPS link opens in your browser, including web addresses that end in a filename. On desktop, a local folder link opens that folder in the system file manager. Expanding a tree row still navigates the built-in tree.

Choose **Settings → Files & preview → Open files with** to open supported files in Achbit Reader or Visual Studio Code. To include runtime directories in the conversation file tree, turn on **Show runtime files** on the same page. It starts off. To find a local original, right-click a file link or an output and choose **Show in folder**. macOS and Windows select the file. Linux opens its containing directory.

Clicking a recognized archive, installer or unsupported binary takes you to its original location. Achbit does not run or unpack the file. For an unfamiliar file type, a local desktop click can check up to the first 8 KiB under the original file permission. The sample can miss a binary signature farther into a file. Use **Show in folder** if the file cannot be previewed. A remote session cannot reveal a remote path on your computer. A saved copy without an available original stays in the archive viewer.

Hover over a table or focus it with the keyboard to copy its cells, save a picture or open a larger view. Wide tables scroll within the message. In the larger view, press `+` or `-` to zoom and `0` to reset. Saving an image uses the whole table, including columns outside the visible area. Very large tables scale down to fit the image limits.

## Reviewing file changes

The list below an answer initially shows up to three edited files. Expand it to see the rest. Select a filename to compare just that file, or choose **View changes** to open the turn’s comparison and switch files in the Reader.

- **Previous change** and **Next change** jump between edits in the selected file. Expand a folded range to read unchanged lines.
- **Settings → Files & preview → Diff layout** controls the comparison. **Inline** (default) places deletions and additions in one column. **Side by side** puts the original on the left and the result on the right.
- The green and red totals count added and removed text lines. If you see **3 counted** on a seven-file turn, the figures cover only the three files counted so far. Binary files have a separate count and no line comparison. Expand any reported error to see which file could not be read.

For a single tool’s recorded edit, expand its row in the execution details. The file list below the answer covers the whole turn.

## Data and storage

Opening **Settings → Data & storage** starts a scan of chats, workspaces and caches. Choose **Scan again** to refresh the figures. Scanning leaves files intact. Shared space, rebuildable data and expected release can overlap. A release estimate excludes shared database space that may remain allocated after deletion. Review the source and child agents before permanent removal. Unrecognized directories need inspection. Archiving hides a chat from the ordinary list and leaves its history settings in place. When removing a project, its chats remain in the ordinary list with history sharing off unless you explicitly allow it.

**Automatically summarize recent tasks** starts off. Enabling requires confirming a model and connection. The initial recommendation counts distinct main tasks from the last 30 days. Changes in usage do not switch the confirmed connection. The worker can send limited excerpts from tasks with tool activity, failure or edited requests in the last 30 days. This incurs additional model usage. It checks for active work before sending. A running model call, tool, managed process or runtime setup and cleanup defers the next summary. Waiting for a reply, approval, scheduled wake-up or retry timer allows summaries of other eligible chats to continue. A chat with an unfinished run or incomplete history index remains ineligible until it is ready.

**Summarized tasks** shows the newest 100 summaries first. A plus sign means more are available. Choose **Load earlier** to append another page or **Refresh** to return to the latest page. Opening a source takes you to the original message. Removing a summary keeps its source chat and prevents automatic regeneration of that summary. Changing lookup permissions resets the list on the next request. Ordinary chat, compaction within an active conversation and on-demand retrieval are separate.

## Markdown text, footnotes and images

In the built-in Markdown reader, switch between **Preview** and **Source**. When the preview has headings, open **Document outline** to jump to a section.

Conversation messages and Markdown files use the same emphasis rules: for example, `**标签：**正文` emphasizes the label and colon, not the following text. Each rendered document owns its footnotes, including links back to repeated citations. A question option keeps its paragraphs and image descriptions readable as text; selecting it still submits the option ID.

In a Markdown file, a relative image path starts in that file’s directory. Images are read through the source Session’s existing workspace or directory grant. Picking a single file does not grant access to its neighbors; an archived document without a directory does not borrow the current workspace. Use an explicit image resource or an HTTP(S) URL in those cases.

## Folded Shell results

Expand a running command to follow its output. Scroll up to pause automatic following and return to the bottom to resume. The panel shows standard output followed by standard error. Use the copy button to copy both streams, or the command when there is no output. Open execution details to inspect the status and available diagnostics.

A completed Shell row displays its command and status immediately. Opening the row loads its captured standard output and error by the original completion event and record identity. Reopening the row reuses the loaded text while the reading view is retained. Failed, cancelled and active operations continue to carry their existing diagnostics. A historical edit that removes the original completion also removes its detail from subsequent reads.

Desktop clients request this representation with `Accept: application/vnd.achbit.desktop-history.v1+json` on the projection endpoint. Ordinary projection reads and exports retain full activities. An installed activity renderer that consumes complete records shares one full projection read for that desktop view.

## Explicit transcript readers

Clients using `POST /api/conversation/sessions/:id/read` with `view: "transcript"` can request the tail or a page around a sequence. The response carries the reading range, adjacent positions, navigation, and the records referenced by its timeline. The last group in a turn carries the file summary. Current controls accompany the latest page. Large turns can split after 24 rows at an independent source group.

## Explicit revision-window clients

A successful `GET /api/conversation/statuses` may include `x-achbit-reading-window: 1`. This advertises support for an explicit revision-bound read. The response body is the status array.

```
POST /api/conversation/sessions/:id/read
{"view":"readingWindow","throughSequence":8898,"limit":12}
```

`throughSequence` is the **current exact revision**, not an upper cutoff into archived history. `limit` is 1–24 rows (default 12). Omit `anchorKey` for the tail, or supply an actual transcript row key for a window containing that row. For messages this is `timeline.streamId ?? message.messageId`, not the timeline ID. `before`, offsets and detail selectors are not supported on this view. Other read views retain their original semantics.

The original read envelope has `sessionId`, `revision`, `view`, `items: []`, `nextBefore: null` and one additional field:

- `readingWindow.kind: "ready"` includes `anchorKey`, zero-based `startIndex`, `totalRows`, `rows` and `navigation: {keys,labels}`. Each row carries `key`, `timelineId`, `sequence`, optional `streamId` and the **complete** canonical `message`. The navigation lists every user row in transcript order. Rendering uses the normal message component; a page is not a complete projection and carries no mutation authority.
- `readingWindow.kind: "requiresProjection"` contains no partial body. Mixed or dependent surfaces, non-completed runs, empty histories and out-of-budget windows use the ordinary projection. The v1 server bounds replies to 256 KiB and at most 4,096 user navigation entries; it never abbreviates the body to meet that budget.
- `conversation_read_revision_changed` requires a fresh current status. `conversation_read_anchor_not_found` denotes a missing named row in a supported timeline. A rejected request, malformed stream, inconsistent lineage, denied read or broken history is not a successful fallback.

A relationship-only journal read can reject a family as ineligible without constructing its transcript. Explicit snapshot reads validate the history and current child state. The Session caches up to two version-checked archive snapshots, regardless of serialized size. An idle snapshot expires after 30 seconds, and an auxiliary child read preserves retained roots. Explicit transcript readers can reuse a split turn and its most recent neighbor while their journal tips match. Both caches live in the Session service process. When retained data changes, the service records entry counts and serialized bytes for each cache in `session-cache.log` in the Host log directory. Byte totals measure retained buffers; process memory also includes working data used to read, decode and display a conversation.

The Session can negotiate `application/vnd.achbit.reading-facts-v1+json-seq` in addition to the old `application/json-seq` on its private, service-authenticated complete journal read. This reduces transport of identical leading context message descriptors, not the available facts. Only whole byte-identical leading JSON elements in the immediately previous context of this read can be referenced; all metadata and divergent suffixes remain in the stream. The Session reconstructs every logical event, checks sequence/identity and the terminal count/permissions, then uses the ordinary reducer. A continuing Actor receives independent nested request records and reuses its single recovered state when it opens; no Provider input is shortened. Older Kernels return the full stream or envelope. The journal remains the durable source. A SQLite index accelerates permission replay at startup.
