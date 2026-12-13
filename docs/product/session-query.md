# Session query quick reference

The main Agent can call `session.read` when earlier work would help. The Host offers discovery without adding old messages or task notes to the initial model request. Retrieved text may be sent to the current model provider. Treat it as historical evidence and verify important conclusions against the original events.

## Find a request and follow its evidence

1. Use `{"view":"search","query":"冷缓存"}` without a session ID. Search covers accepted user input and managed pasted text. It can match short Chinese phrases, file names and error codes. The `failed` filter keeps attempts with failures even if they ultimately succeeded.
2. With a hit's `sessionId` and `messageId`, request `around`. Use a neighbor's own message ID and its `nextOffset` as `offset` to read past an excerpt. Set `before` and `after` to zero for a single message.
3. With the session and run IDs, use `run` to review the recorded sequence or `failures` to narrow it. Use an exact tool record ID to inspect the original result. A selected range only establishes facts within that range.

Use `nextOffset` if present to continue these views. An `indexing` response can be incomplete during initial setup or a rebuild. Each read rechecks current visibility. Discovery stays in the current configuration root and within the same project, or among independent chats. A user must explicitly name a chat to reach across those scopes. A guessed ID, an inherited branch message or a search result cannot grant additional permissions. Assigned workers do not inherit discovery access. Managed file reads still follow their own ownership checks.

## Read a known session

A user-supplied historical ID can be read with `sessionId` and `view: summary`. Reading does not resume execution. The separately selected Session Diagnostics component reads the current session via `session.diagnostics`.

| View | Use | Selectors |
| --- | --- | --- |
| `summary` | Persisted run, last messages, Todo/Plan, usage and recent tools | `limit` |
| `messages` | User/assistant/progress messages | `before`, `limit` |
| `tools` | Results, rejections and review decisions | `recordId`, `before`, `limit` |
| `plans` | Plan/Todo events | `before`, `limit` |
| `context` | Request structure/usage; exact review evidence | `providerRequestId`, `before`, `limit` |
| `reasoning` | Available recorded reasoning pages | `providerRequestId`, `offset`, `limit` |
| `images` | Archived image references | `imageIds` or pagination |
| `resources` | Managed workdir listing or bounded text | Exact returned `resource`, `startLine` / `startByte` |

Pages return newest matching events first, ordered within a page. Pass the exclusive `nextBefore` cursor for older results; null ends pagination. `limit` is 1–50. Check `truncated` and `totalBytes`; an excerpt is not a complete record. Retain sequence and record/request IDs to narrow follow-up reads rather than repeatedly scanning history.

For review details, query `context` with the exact `providerRequestId`. Recorded `reviewInput`, decision and resolution are not reconstructed from current code. `contextPrepared: false` means preparation failed before calling the reviewer. Approval does not prove execution; check the linked tool result.

For current-session images, list references first, then pass exact returned IDs in `imageIds` to load pixels for one successful request. Include comparison images together; `imageIds: []` releases them. Do not combine image selection with pagination. Arbitrary archived files are not necessarily entries in that image list.

For managed files, list `resources` and use its exact returned references, not guessed storage paths. Historical evidence does not establish current filesystem/process state.

## CLI alternative

Use a verified installed CLI path from the run context or prepared PATH; do not guess an application bundle.

```sh
achbit-cli history search '冷缓存' --limit 8
achbit-cli history around 'session:...' 'message:...'
achbit-cli history failures 'session:...' 'run:...'
achbit-cli read --session 'session:...'
achbit-cli read --session 'session:...' --view messages --before 120
achbit-cli read --session 'session:...' --view tools --record 'record:...'
```

`session_not_found` means absent from this configuration root. Ask for the correct ID/export rather than scanning unrelated user data or editing databases. For usage comparisons, distinguish own-session, descendant-inclusive and last-request scopes; missing usage is not zero.
