# Interactive component previews

Show a self-contained HTML demo, interactive explanation or design review **in the reply by default**, near the text that introduces it. Deliver the archived artifact and use its returned reference in the fence below. Several scenes can share one document. The sidebar Reader gives the same archived version more room; use the sidebar browser when reviewing an actual application, development server or navigation between URLs. Ordinary explanations, source code, documents and links retain their own presentations.

## Inline reference

An `achbit-preview` fence renders an archived HTML artifact interactively. Use the actual artifact URI returned by the existing archive and delivery tools:

````markdown
Here is the component:

```achbit-preview
artifact://<the returned artifact ID>
```

Continue the explanation here.
````

The preview block contains the reference; the artifact holds the HTML. An ordinary `artifact://` link in a conversation stays a link until clicked. For a fixed `text/html` artifact, that click and its output-row action open the exact archived version in the same isolated interactive Reader as the inline preview. Different versions stay separate even if their workspace path is identical; missing archive bytes are reported, not replaced with the current file. Other file-backed deliverables retain their ordinary file viewer. Opening an HTML path from the file tree, an attachment, or a workspace file link is still a read-only document preview. An ordinary HTML code fence displays source.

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

Conversation previews are horizontally centered in the available pane. In the sidebar Reader, components are centered on both axes and viewport-filling apps use the full preview area. A component keeps its natural size when it fits. Wider content can use spare pane space; when constrained it reflows first, and a fixed-width component scales down only when its minimum width cannot fit. If fitting the iframe changes the document’s own preferred width, the preview follows the available conversation or Reader width rather than repeatedly shrinking and expanding. Resizing that outer pane lets it measure again without reloading the document. Tall flow content scrolls rather than shrinking all its text; a height derived from the iframe viewport uses the available preview room rather than repeatedly feeding that height back into itself. Viewport-filling apps reflow at the available pane width without reloading. On a plain component, hover over the preview, tap it or focus its card with Tab to reveal More preview actions (source, save image and reload) and View this version in the sidebar. The controls stay visible while the pointer or focus is in the preview, including its toolbar. A declared design shows its title, actions entry and available scene/adjustment controls without first focusing the preview. Each placement owns temporary interaction state; the four most recently used preview rows stay mounted while scrolling in the current conversation. Returning to a cached conversation resumes its mounted previews. Reopening a released view starts the archived version again. Preview interactions are local to the view, separate from model calls and Session history.
