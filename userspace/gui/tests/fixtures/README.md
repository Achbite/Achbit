# UI acceptance by surface

Use mixed Chinese and English content in both interface languages. Start at the user's entry point and reading position. Include consumers affected by shared components, layout, themes or input handling. Build the workbench once from the repository root in the development container. Run each relevant switch separately with Chromium. If the container lacks Chromium, run the Node command from the same checkout on the host with `CHROMIUM_BIN` set to the browser executable.

```sh
pnpm --filter @achbit/client exec vite build --config tests/manual/vite.config.ts
node userspace/gui/tests/manual/interaction-check.mjs --long-text
```

- **Conversation body** — Use `--long-text` for [the 50k sample](long-text-render-test-50k.md) in `reader-workbench.html?artifactOpening=long-text`. Check the beginning, middle and end, selection and copying, code, lists, footnote return, wide tables, formulas, diagrams, images and fallback text. For streaming changes also interrupt and resume a live response, scroll up while text arrives and return to the latest message.
- **Previews and files** — The conversation fixture supplies the [archived HTML](long-text-preview.html) and [local image](long-text-flow.svg). Opening the Markdown file alone does not supply the archive. Use a real [preview reference](../../../../docs/product/interactive-previews.md) for delivery. Check inline and side views, version changes, missing content and return focus with `--preview-checks` and `--artifact-opening-checks`.
- **File tree and paths** — Use `--reader-tree` and `--file-paths`. Expand and collapse nested folders, open and switch files, check long and duplicate names, keyboard navigation, scroll position and failed reads.
- **Changes and Diff** — Use `--change-review` and `--diff-layout`. Exercise added, edited and deleted files, long lists, Home/End, rapid file switching, preview dismissal and reading position across inline and side-by-side layouts.
- **Input and activity** — Use `--composer-overlays`, `--attachment-checks` or `--approval-message` as applicable. Check draft selection after preview, keyboard focus and Escape, tool progress, pending decisions, errors and terminal states. Open the actual task, member or plugin surface when it changes.

Check relevant light and dark themes, narrow and wide layouts, keyboard and pointer paths, and focus after navigation. Record what ran, any uncovered states and which results came from fixtures, a live session or the native application.
