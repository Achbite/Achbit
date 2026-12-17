# Interactive component previews

Show a self-contained HTML demo, interactive explanation or design review **in the reply by default**, near the text that introduces it. Deliver the archived artifact and use its returned reference in the fence below. Several scenes can share one document. The sidebar Reader gives the same archived version more room; use the sidebar browser when reviewing an actual application, development server or navigation between URLs. Ordinary explanations, source code, documents and links retain their own presentations.

The session working directory is writable scratch space for drafts, screenshots and other temporary files. Use its workspace handle with a relative path such as `preview/index.html`. Achbit cleans up the directory when the session is deleted. Only the version shared inline needs an artifact reference.

Base the preview on the current screen and supplied examples. At delivery, aim to check the rendered layout and try the key interactions in the connected built-in browser or an approved container with Chromium. If neither is available, the draft can still be shared with a note about what remains unverified. Launching a host browser can trigger macOS Keychain prompts.

## Inline reference

An `achbit-preview` fence renders an archived HTML artifact interactively. Use the actual artifact URI returned by the existing archive and delivery tools:

````markdown
Here is the component:

```achbit-preview
artifact://<the returned artifact ID>
```

Continue the explanation here.
````

The preview block refers to the archived HTML. An ordinary `artifact://` link stays a link until clicked. Opening a fixed `text/html` delivery from the conversation or output list uses the same isolated interactive Reader as the inline preview. Versions at the same workspace path stay distinct. If archived bytes are missing, the Reader reports the error. Other file-backed deliveries use their ordinary viewer.

An HTML path opened from the file tree, an attachment or a workspace file link uses a read-only document preview. An ordinary HTML code fence displays source.

For a local form demo, omit the form action and handle `submit` in the preview. The isolated frame supports submit buttons and `requestSubmit()` for these local interactions. It never grants permission to send a form. Use a regular button for other actions.

## Optional scenes and quick adjustments

A normal HTML component needs no metadata. For a scene-based or adjustable design, include one inert JSON declaration in the archived HTML. Achbit supplies the navigation and adjustment panel; the author chooses meaningful controls, labels, defaults and effects. Do not draw a second copy of the same navigation in the canvas. Steps *within* a scene can have their own controls.

```html
<script type="application/json" id="achbit-preview-design">
{"version":1,"pages":[{"id":"before","label":"Before"},{"id":"after","label":"After"}],"controls":[{"id":"size","label":"Type size","type":"range","min":12,"max":32,"step":1,"default":16}]}
</script>
<section data-achbit-page="before">Original</section>
<section data-achbit-page="after" hidden>Revised</section>
<script>
addEventListener('achbit:preview-change', ({detail: {page, values}}) => {
  document.body.style.fontSize = values.size + 'px';
});
</script>
```

- `pages` and `controls` are optional. Give each entry a unique ID within its list: start with an ASCII letter, then letters, digits, `_` or `-` (48 characters total). Page labels and field labels are display text, not HTML. The first page is initially selected. Two or more pages get a page counter, previous/next and a scene list. Use `"navigation":"segments"` for peer alternatives instead. Marked `data-achbit-page` regions switch via `hidden`; alternatively render the scene in the event handler. Keep the first scene usable standalone.
- Controls: `range` takes finite `min < max`, positive `step` (defaults to 1) and an in-range, step-aligned numeric `default`; `choice` takes 2–24 distinct strings in `options` and one of them as `default`; `color` takes a six-digit `#rrggbb`; `toggle` takes a boolean. A small choice set is segmented; larger sets use a picker. No controls means no adjustment button. Use just the few settings that affect this specific work.
- After readiness and each view change, the frame receives the local `achbit:preview-change` window event with `{page, values}`. `page` is an ID or `null`; `values` maps control IDs to their current typed values. Handle it synchronously for immediate visible feedback. Reset restores control defaults without changing scene. Author scripts do not send commands to Achbit. Saving an image captures the current canvas without the host controls.
- `applicationUrl` is optional: use an explicit, already known absolute HTTP(S) application URL without embedded credentials. In its owning desktop session the user can choose **Open full app** in the actions; neither loading the card nor changing a value starts a server or navigates the browser. Do not guess a workspace path or open a live application instead of a missing archive.
- The v1 declaration is limited to 32 KiB of text, 32 pages and 16 controls. Unknown versions or invalid declarations leave the ordinary interactive HTML intact. These controls are not a plugin slot, a model call, a file edit or a saved Session preference. To deliver a changed design, archive and present a new version explicitly.

## Content and versions

Self-contained HTML with embedded CSS, JavaScript and assets can run directly in the isolated preview frame. Compiled components and relative resources can be bundled with the project's existing build tools. The frame provides page interaction, with Achbit Host operations remaining in their existing tools.

`artifact.prepare` archives an existing file and `artifact.present` registers its delivery. A renderer that already returns an artifact ID supplies the archive step itself. Prepare changed content as a new version and present that version; earlier inline-preview references retain their original bytes.

When the native browser is available, **Open in browser** opens the workspace page. **Annotate**, when available, starts a visual review there. For an archived page, Achbit first compares the workspace file with the delivered bytes. If the file has changed, open the latest version from the file tree or choose **Download** to save the displayed version.

## Reading and scrolling

Open **More preview actions** to see the current frame size and a local check of control centers. The viewer samples up to 128 controls, skips hidden or disabled ones and counts centers outside the visible area separately. Scroll or resize to update the counts. The check never presses a button or reads form values. Inspect the layout and try the intended interaction before reporting that it works.

Use **Annotate results** to attach a snapshot to a draft. Only sending the draft shares that snapshot. Saving, archiving and presenting HTML each have their own receipt. A delivery receipt confirms the archived version, without making any claim about what appeared on screen.

A component keeps its natural size when it fits. Conversation previews are centered horizontally. The sidebar Reader centers components on both axes. Wider content reflows first. Fixed-width components scale down only when their minimum width cannot fit. Viewport-filling apps use the available pane and reflow on resize without a reload.

Scroll inside a tall inline preview to reach controls below the fold, even during playback. At the top or bottom, continued scrolling can move the conversation. While the document is scrolled, Achbit defers measuring its preferred width until you return to the origin. Playback updates can still change the content height.

Give the delivery a short descriptive label. The inline title sits beside **More preview actions** (source, save image and reload) and **View this version in the sidebar**. Designs keep scene and adjustment controls below the content. For a plain file named only by its HTML filename, hover, tap or focus the preview with Tab to reveal the actions.

Each placement has its own temporary interaction state. The four most recently used preview rows stay mounted while scrolling in the current conversation. Returning to a cached conversation resumes its mounted previews. Reopening a released view starts the archived version again. Preview interactions are local to the view, separate from model calls and Session history.
