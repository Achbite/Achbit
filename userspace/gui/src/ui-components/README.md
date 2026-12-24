# Shared GUI components

`index.ts` is the built-in component catalog and import entrypoint. `UI_COMPONENTS` pairs each name with its actual implementation, purpose and optional composition base. Named exports resolve those same functions; registration adds no React wrapper, global instance store or lifecycle. Existing modal, select, switch, resize and icon implementations are reused rather than copied.

Use `SearchField` for sidebar searches. The default subtle field and the outlined variant share the icon, input and focus behavior. Provide a localized accessible label and keep query handling in the feature.

## Reuse before adding

1. Look up `UI_COMPONENTS` before writing a control. Import components from `ui-components`, not their implementation files. Icon names, props and `UI_ICON_ROLES` are exported here too; the existing `AchbitShellIcon` name is an identity-preserving alias of the same `UiIcon`.
2. Use the existing props first: Button variants (`ghost`, `secondary`, `primary`, `outline`, `danger-ghost`, `danger`) and control sizes (`compact`, `standard`, `large`).
3. Compose a small specialized component when a semantic use needs fixed defaults. `CloseButton → IconButton → Button` is the example. Keep ordinary feature layout local; do not subclass React components or copy their chrome.
4. Register a genuinely new reusable component in `UI_COMPONENTS` and expose its typed named export. Register a composition's `base` when applicable. Component-local imports may use implementation files to avoid catalog cycles.

```tsx
import { CloseButton, PanelHeader } from '../../ui-components';

function DetailsHeader({ title, closeLabel, busy, onClose }: {
  title: string; closeLabel: string; busy: boolean; onClose(): void;
}) {
  return <PanelHeader>
    <h2>{title}</h2>
    <CloseButton aria-label={closeLabel} disabled={busy} onClick={onClose} />
  </PanelHeader>;
}
```

Choose the variant by the action's role on its surface. Use ghost actions in a rail or message, outline for a compact standalone action such as applying a filter or installing a plugin, and primary for the main action in a form. Form actions stay neutral. Reserve the strong fill for committing an input or an explicit approval. Use danger-ghost for opening a removal review and danger for the final destructive action. Keyboard focus should preserve the control's role and show one visible boundary.

Labels and tooltips arrive localized from the owner. Icon-only controls require `aria-label`. Native refs, form attributes, event handlers and `data-ui-*` ownership/action markers pass through to the real control. The default button type is `button`; submitting forms opt into `type="submit"`.

`SegmentedControl` groups related choices. Use `RadioSegment` for a native radio group with an immediate selection, or `Button` for pressed filters and choices with an explicit commit action. Keep the value, group name, keyboard policy and action handlers with their owner. Both paths use the shared selection surface.

A close glyph does not decide what closing means. The owning feature retains view dismissal, tab closure, plan cancellation, question skipping, resource cleanup and error handling. `ModalDialog` continues to own modal focus containment, return focus and busy dismissal rules. Primitives add no Session mutations or independent keyboard-dismissal layer.

Review each new or changed operation, including changes within existing files and author-controlled preview sources. Match its behavior to the catalog, compose existing controls where only their layout differs, and keep domain-specific state with its feature. Record the concrete reason for a distinct interaction when a reusable control does not cover it. A new reusable family has one typed entry in this catalog.

## Appearance

`controls.css` owns primitive geometry and states. `achbitDesignTokens.css` owns control size, icon size, spacing and radius variables; colors continue to come from the existing `config/ui/palette.json` semantics. Feature classes position controls and headers, but must not redefine their hit targets, glyphs or hover/focus/disabled chrome. Native window controls and content-specific image controls remain separate from ordinary panel actions.

`DisclosureSummary` renders a native `summary` with the shared decorative chevron for ordinary content disclosures. Its parent `details` retains open state and native keyboard/toggle behavior; refs, events, localized children and owner/action attributes pass through. Use `chevronPosition="leading"` when a compact settings label leads with the arrow. The default places it after the label. Feature styles retain placement and surrounding layout. Menus, tree navigation and already specialized disclosure controls keep their existing interaction policies.

### Type, depth and selection

Use the app's scaled type roles: `--ac-font-page-title` for a settings page, `--ac-font-body-large` for a section or notification subject, `--ac-font-body`/`--ac-font-label` for a field or action and `--ac-font-caption` for supporting text. Use `--ac-font-ui` for controls, the reading role for conversation content and the code/mono role for identifiers. Test the actual text and surface together; `muted` and `faint` are still readable text, not disabled opacity. The built-in resting text pairs are checked in `tests/appearance-contrast.test.mjs`; custom palettes and blended/interactive states require separate review.

Ordinary sections are flat. Use `--ac-shadow-small` for a slight lift and `--ac-shadow-panel` for floating surfaces; each theme owns both the short contact shadow and the wider, softer shadow. `--ac-shadow-inset` is an inner edge, not a higher elevation. Add `--ac-modal-scrim` only when input is blocked, never to a status reminder. Native window placement or an OS shadow is separate from CSS painting.

Use `ContextMenu` for pointer-positioned menus. It owns viewport placement, outside dismissal and arrow-key navigation. A feature with a separate anchor can supply it and restore its editing focus when the menu closes.

An action fires once; a toggle reflects persistent `aria-pressed` state; a picker, switch and page navigation expose their corresponding selection, checked or current-page semantics. Ordinary selected buttons, segments and list choices share the flat `--ac-selection` background with `--ac-foreground-strong` text. Do not add a bottom or side accent strip, raised shadow or a separate tint on hover. Keep meaningful checkmarks, radio indicators and data colors. Hover and keyboard focus are independent of selection: keyboard-only focus cues must remain visible, including in forced colors. Success belongs to the completed operation, not to every selected action. Do not hide an available action merely because the containing pane is narrow. Size from the pane that changes, wrap controls when needed and keep scrollable details with their owner.

## Framework layers and entry points

Start with the owner of the change. Source paths in this table are relative to `userspace/gui/src`.

| Layer | Where to work | Registration or contract |
| --- | --- | --- |
| Theme and assets | [theme](../theme), [icons/registry.tsx](../icons/registry.tsx), [design tokens](../achbit-gui/styles/achbitDesignTokens.css) | `config/ui/palette.json` owns published color keys. Typography and palette settings own applied variables. `theme/nativeControls.css` styles native controls and scrollbars. Shared React control chrome is in [controls.css](controls.css). |
| Shared UI components | [index.ts](index.ts) and the implementation beside it | The catalog lists each component’s family, purpose and implementation. Use the exported name and family. `base` records composition. Glyph definitions live in the icon catalog. |
| Cross-feature interactions | [components/shared](../components/shared), [useDismissibleLayer](../components/shared/useDismissibleLayer.ts) | Focus modality, dismissal, resizing geometry and auto-dismiss are shared behaviors. Feature controls supply trigger, roots, timeouts, text and callbacks. |
| Workbench and containers | [AchbitWorkbenchLayout](../achbit-gui/layout/AchbitWorkbenchLayout.tsx), [workbench styles](../achbit-gui/styles/achbitWorkbench.css), [transcript viewport](../components/local-agent/useConversationViewport.ts) | The workbench owns the grid, sidebar, settings pane and layout regions. The feature viewport owns scrolling, restoration and bounds. Reader width and overflow belong to its pane. |
| Feature presentations | [conversation and Reader](../components/local-agent), [settings and model services](../components/settings-center), [folder selection](../components/workspace-open-dialog), [window controls](../components/window-controls) | Keep views, their local components, styles and hooks with the feature. Shared text rendering enters through [presentation](../presentation). |
| View state and services | [state](../state), [services](../services) | Stores own drafts, selections, cached reading state and transient notices. Services own requests, subscriptions and Host adapters. Session owns committed conversation facts. |
| Display extensions | [slot catalog](../../../../config/ui/plugin-slots.json), [React region mount](../ui-plugins/UiRegion.tsx), [runtime](../ui-plugins/runtime.ts) | The catalog drives Host admission and discovery, GUI types, built-in regions and settings contribution selection. Installation and rendering use the same public IDs. |
| Diagnostics | [useUiOwner](../ui-ownership/useUiOwner.ts), [Debug collector](../debug/registry.ts) | A mounted owner declares stable action/part identities. It supplies observations from the actual instance and unregisters on disposal. |

### Compose and register components

Features can compose shared controls, patterns and layouts directly. Give a reusable layout typed children or named content slots and pass domain actions in from the feature. For example, `PanelHeader` arranges its children while the caller decides whether closing dismisses a reader, cancels an operation or needs a decision about edits. Choose a menu for commands and a select for values. The user's action, keyboard behavior and state owner determine the contract.

The public component entry point shares code. The catalog and manual fixture help authors discover and compare its states. `plugins template ui` distributes starter files that the recipient maintains. Installed display modules resolve published slot IDs at runtime and own resources for the lifetime of their module or view. Diagnostic action IDs identify mounted interactions. Review changes at the corresponding entry point and at a real consumer.

### Component and surface names

| Responsibility | Naming and example |
| --- | --- |
| Reusable control | PascalCase by interaction, e.g. `IconButton`, `NativeSelect`. Keep its implementation, styles, catalog entry and typed exports together. |
| Feature presentation | Name the subject and the interaction, e.g. [ModelSettingsHelp](../components/settings-center/model-services/ModelSettingsHelp.tsx) or [UsageCost](../components/settings-center/model-services/UsageCost.tsx). Standard control props carry focus, refs, accessible names and business callbacks. |
| Layout, pane, dialog and menu | `Layout` arranges regions. A pane or panel owns a bounded area. `Dialog` carries modal focus. `Menu` offers actions. For example `.achbit-gui-settings-panel` occupies a workbench grid cell and uses the existing native-overlay marker. `ModelPickerDialog` uses a native dialog inside settings. |
| Hooks and utilities | `use…` for a React lifecycle, e.g. `useSettingsHelp`. Describe the value or effect of pure helpers, e.g. [usageFormatting](../components/settings-center/model-services/usageFormatting.ts). Keep imported names explicit at a call site such as `requireServiceData(response)`. |
| Public and diagnostic identities | Slot IDs name extension points (`composer.model`, legacy `navigation`). Owner, action and DOM part IDs identify a mounted interaction. Preserve existing manifest, settings and Debug IDs when reorganizing implementation files. |

### Slot roles

Each key in the [shared catalog](../../../../config/ui/plugin-slots.json) is an existing public ID. Its single role defines how it participates. `region` gives a built-in replaceable region. `view` selects a display renderer. `settingsContribution` composes installed sections in order. `toolResult` selects per tool ID. `theme` applies scoped styles. The Host exposes the same ID order through development discovery. [slots.ts](../ui-plugins/slots.ts) derives the frontend types and region list. `useUiOwner` exposes diagnostics for actual mounts. New public extension points follow the [display plugin contract](../../../../docs/product/ui-plugins.md).

### Shell calls in conversation history

Use the command as the primary text in the [conversation tool row](../components/local-agent/ToolActivityDetails.tsx) and the [external member history](../components/collaboration/AttemptActivity.tsx). Keep the collapsed command on one line and reserve space for its disclosure and state at narrow widths. Expansion reveals the complete wrapping command, available output and relevant exit or interruption details. Present each fact once. Transport, adapter and sandbox diagnostics belong with diagnostic details.

Routine completion and ongoing work use quiet text or a small progress indicator. Distinguish an interrupted call or a missing terminal result from a reported exit code. Emphasize the specific operation requiring a decision and put its action with the request. A [foreground shell wait](../components/local-agent/BlockingShellPrompt.tsx) uses the same call identity and the available runtime actions. The member reader presents the assignment as a task. Verify keyboard disclosure, long commands and short screens with ordinary execution and attention states.

### Drawing order

[Workbench styles](../achbit-gui/styles/achbitWorkbench.css) define the ordering of the grid surface, titlebar, navigation and feedback inside the workbench. [Window layers](../theme/windowLayers.css) order body-level update notices, navigation and path menus, permission menus and appearance errors. Their names describe the presenting surface. Sticky table cells, card decorations and relative positions inside a component keep local stacking values. Native dialogs and manual popovers use the browser top layer and their actual opening order. A platform child WebView has a separate drawing surface. Declare an intersecting obstructing element with the existing `data-native-overlay` marker when it should cover that view. [Native view bounds](../components/local-agent/nativeBrowserLayout.ts).

## Containers and feedback

The workbench's leading controls keep one hit target per action. Folding the project directory does not replace the sidebar switch or remove the new-chat and settings anchors. Only the directory scrolls and its lower edge fades only if more rows follow. The new-chat and settings pills rest on the sidebar without a fill. At rest, a project row shows an open or closed folder. Hovering that row or keyboard-focusing its toggle shows the disclosure arrow in the same space. The Projects and standalone Conversations headings each toggle their own list. Both show their directional chevron on hover or keyboard focus, and keep the adjacent create action independent. Hovering its gear or label emphasizes the whole button; leaving clears that emphasis, including after returning from settings. Keyboard-only focus marks its boundary; its hit area and gear anchor do not move when the label folds away. Settings replaces both the session directory and main content; its own groups navigate inside that surface. Closing returns to the mounted workbench without changing its rail choice or draft. A narrow drawer must not change the desktop pane width or silently discard another surface's edit.

In the workbench, task rows are read-only progress, not numbered controls. Show the reported text and status, including interrupted runs; do not generate an ordinal or a completion badge. Leave numbers in user content intact. Allow task titles to wrap against the complete translated status. Move the status below the title when a short phrase no longer fits beside it, measuring the row rather than the window. Expand deliveries inside their own card without replacing progress or child-agent information. Use the existing button variants for actions: no resting outlines or inset rings. Retain keyboard focus, selected and disabled states, and the boundaries of editable fields and independent surfaces.

Use the shared native scrollbar on both axes. Show the thumb while scrolling and give the pointer time to reach it after the last wheel or trackpad event. Hovering a vertical rail never reveals a resting thumb; once scrolling reveals it, resting on the rail or dragging keeps it visible. A horizontal rail keeps its hover reveal, so a wide table still announces sideways overflow. Use a wider hit target than the painted thumb; do not resize the viewport when its appearance changes. Panes whose rows truncate their labels, such as the navigation directory, scroll on the vertical axis only; horizontal scrolling stays inside content that owns it, such as tables and code. The scrollbar and the pane separator own disjoint lanes. A press belongs to its starting control until release or cancellation, even if the pointer crosses the boundary. Preserve keyboard scrolling and separator keys; nested panes keep independent scroll positions.

Identify the element that determines available width, the node that scrolls and the surface that owns focus. For a resizable pane, derive layout from its own bounds. Keep horizontally overflowing code or tables inside their content region. Recheck the same control with the sidebar, Reader or settings dialog open. Share one accessory row for file changes, return to latest and Reader input expansion. Keep it close to the editor and clear only the part of the rim occupied by a moving pet. Present simultaneous live windows as offset, borderless images; hovering or focusing one reveals its show-window glyph and independent hide button. The picture and glyph activate the same exact target; moving a preview or hiding it never activates its source. Join the active Reader tab to the document and file tree without a top stroke. Fade the scrolled conversation at its top edge without masking controls or the first line at rest.

| Interaction | Owner and observable result |
| --- | --- |
| Enter or revisit a conversation | The transcript viewport owns the body anchor, offset and distance to the tail. The navigation rail owns the visible range of ticks. Check both after a jump and after switching away and back. |
| Submit a message | Composer owns input and immediate feedback. Correlate the command receipt, Session commit, projection and matching message in view through their existing identities. Handle a reply after a switch in the originating session. |
| Show help inside settings | Short descriptions use the shared settings help surface. A pointer can cross to the text. Escape closes the innermost active layer. The containing dialog owns modal focus and its eventual return. Interactive help uses a surface with focusable content. |
| Report a result or condition | Use the affected control for local feedback, the session's existing event area for transient session notices and the workbench banner for a persistent application condition. A decision that blocks progress belongs to its existing decision owner. Each owner handles dismissal, replacement and cleanup. |

### Choosing a feedback surface

Choose by the affected object, whether the condition persists, and whether the user must respond. The examples below identify current production owners. The workbench and each conversation have separate notice scopes. [Sidebar read markers](../achbit-gui/layout/useReadRunMarkers.ts) track which terminal run states were visible on this desktop. Dismissing a notice leaves those markers and the Session journal unchanged.

| Surface and trigger | Layer and container | Dismissal, focus and accessibility | Current implementation |
| --- | --- | --- | --- |
| Tooltip. The user hovers over or focuses a control with a short description. | Anchor the description to its control inside the active panel or dialog. Settings uses a manual popover in the browser top layer. | Associate the control via `aria-describedby` and the text via `role="tooltip"`. Allow pointer travel to the text. Escape closes the hint while the outer dialog remains open. Put interactive content in a popover. | [SettingsHelp](../components/settings-center/SettingsHelp.tsx), [model settings trigger](../components/settings-center/model-services/ModelSettingsHelp.tsx) |
| Popover, listbox or menu. The user opens choices or commands for a specific object. | Keep the anchor, popup and any portalled roots in the same dismissal boundary. The theme listbox uses a manual popover. The sidebar menu is portalled to the document body. | Match the keyboard interaction to the role. The sidebar menu supports arrows, Home and End. The theme picker tracks the selected option. Outside pointer, focus leaving, selection and Escape follow the active surface. A keyboard dismissal returns focus as appropriate. | [ThemePicker](../components/settings-center/ThemePicker.tsx), [SidebarMenu](../achbit-gui/layout/SidebarMenu.tsx), [dismissal hook](../components/shared/useDismissibleLayer.ts) |
| Auto-disappearing toast or session notice. An operation emits a recoverable informational, success or warning result. | Pass `sessionId` for the originating transcript. Omit it for workbench actions such as copying a chat ID. Leave the sidebar Settings and update controls clear. The store deduplicates by scope and business key. Keep control-specific feedback on its trigger. | Each stack announces politely with `role="status"`, keeps focus in place and exposes a named close button. By default it retains up to three items for eight seconds each. It shows the latest warning or, if none, the latest item. **+N** reveals the rest. Required actions or persistent errors stay with an actionable owner. | [UiEvents](../state/uiEvents.ts), [UiEventStack](../components/local-agent/UiEventStack.tsx), [local expiry](../components/shared/useAutoDismiss.ts) |
| One-time recovery offer. A run ended with unapplied queued messages. | Inline in the originating transcript; no window layer, modal, focus transfer or toast timer. | Only seeing the offer in an active, visible transcript records presentation. On re-entry there is a quiet history disclosure. An explicit × durably hides only the displayed command IDs. Neither receipt edits the journal or sends a message. | [UnappliedInputs](../components/local-agent/UnappliedInputs.tsx), [presentation receipts](../state/unappliedInputReminders.ts) |
| Persistent banner or announcement. A condition remains relevant across the workbench. | The current interface-update banner occupies the named window update-notice layer. Its service owns availability and errors. A new publication channel would also need an audience and an acknowledgement policy. | The update notice remains while the service reports the condition. It provides a status region, keyboard-accessible reload action and expandable error detail. Any subsequent reload confirmation has its own decision and focus boundary. | [InterfaceUpdateNotice](../components/shared/InterfaceUpdateNotice.tsx), [update state](../services/interfaceUpdates.ts), [reload confirmation](../components/shared/InterfaceReloadDialog.tsx) |
| Blocking modal. The user must act before the operation can proceed, such as deciding whether to restart with unsaved work. | Open `ModalDialog` in the window that owns the decision. The native dialog establishes its modal top layer. The feature owns pending state, consequences and confirm/cancel callbacks. | Give the dialog an accessible name, pass an optional `initialFocusRef` for the primary control after opening and `returnFocusRef` for a stable trigger when a menu disappears, contain Tab, respect busy dismissal and restore focus on close. An inner tooltip handles the first Escape. Keep both the decision and its error available for as long as they matter. | [ModalDialog](ModalDialog.tsx), [product update decision](../components/shared/ProductUpdateNotice.tsx) |
| Native desktop reminder. A newly completed run settles while the user is away. | The feature consumes new Host settlement events and the desktop shell selects delivery according to foreground state. The background reminder has its own native window. In the foreground the user's setting controls completion sound. | The background reminder opens without taking focus. Its labelled open and dismiss actions target the originating session or hide the reminder. A generation-checked timer hides the current reminder after eight seconds. Keep the conversation result reachable after expiry. | [completion event consumer](../achbit-gui/layout/useCompletionNotifications.ts), [native reminder](../../../../shells/achbit-gui/src-tauri/src/notifications.rs) |

Check keyboard and pointer input through the visible control. For cross-process diagnosis use the existing [Debug observation commands](../../../../docs/product/debug-control.md). An event without a DOM input has a programmatic source. When reporting that text was visible, combine the matching DOM geometry with an observation of the foreground window.

## Shared interaction policy

All application surfaces use the document-level `interactionFocus` policy (including portals). Pointer-opened panels focus a neutral container; genuine keyboard navigation keeps visible focus and restores its opener. After an outside pointer or Escape, only an unchanged, previously focused action is released. Editors, text selection, newer focus and business selection are not reset.

Transient, non-modal surfaces use `components/shared/useDismissibleLayer.ts`. The feature owns `open` and `onDismiss`; pass the anchor and every portal root in `roots`, plus `trigger` when Escape should restore it. The hook shares outside-pointer capture, focus-outside dismissal, Escape and listener cleanup; it adds no UI store or layer registry. Local nested-page/menu Escape handlers take priority via preventDefault/stopPropagation. Non-focusable hover help uses `escapeCapture: true` so its first Escape closes only the hint even while focus stays elsewhere. Native dialogs, IME composition and repeat Escape are not dismissed by a background layer.

| Surface | Owner / policy |
| --- | --- |
| Compact file-change card | `FileChanges`: explicit hover preview + pinned expansion; outside/Escape clears both. No CSS focus-within visibility. |
| Model and context usage | `SessionModelSelector`, `ContextUsageControl`: shared layer boundary; model subpage Escape remains local. |
| Attachments, permissions, plugin picker | `useAgentComposer`: include permission portal and plugin textarea in the corresponding boundary. |
| Hover/focus help | `SettingsHelp`: shared boundary with capture-priority Escape, no focus transfer. |
| Theme, diagram, file-tree and transcript path menus | Their feature owners use the shared hook; selection, errors, viewport layout and commands remain local. |
| Sidebar menus | `SidebarMenu`: shared dismissal, pointer/keyboard opening and arrow navigation. |
| Native modal dialogs / inputs / persistent content | `ModalDialog`, native editing controls and feature disclosure state; not outside-dismissed by the transient hook. |
| Standalone display plugins | Retain published plugin actions and owned listener/disposal lifetimes; do not import React internals into a plugin. |

For a new transient surface, check outside clicks (including stopped propagation), internal/portal clicks, Tab leaving, Escape priority, keyboard return, pointer cleanup, disabled/removed anchors and unmount cleanup. Visibility and `aria-expanded` must derive from the same state, never independently from `:focus-within`. Do not add per-feature document dismissal listeners or a blanket global blur to solve these cases.

## Validation

When promoting a pattern, record the task, caller, inputs, events, content slots and state owner. Exercise the interaction that led to the shared implementation, including the relevant keyboard, failure and narrow-pane paths. Use the existing fixture or feature tests when they can express the behavior. Check how callers receive subsequent changes and identify any needed migration.

`tests/ui-components.test.mjs` verifies registration identity, composition, native attributes, accessible labels, owner callbacks and region selection. It also rejects feature imports and re-exports that bypass the catalog for registered shared controls or icons. The same import rule covers first-party manual fixtures. Run the existing GUI tests and typechecks in the development container; migrated controls retain their feature-level behavior tests. `tests/manual/ui-components.html` is a backend-free catalog fixture using the registered production components for desktop/narrow layout, button states, form submission, modal dismissal and focus return.

From the checkout in the development container, `pnpm --filter @achbit/client review:ui` lists changed controls, styles and nearby state changes against HEAD, including untracked GUI sources. Pass `--base <commit>` to review a branch delta and repeat `--source <absolute-source-file-or-directory>` to include author-controlled standalone previews. Each entry has a file and line for individual review. A catalog bypass fails the command. The remaining entries are design review prompts. Inspect the diff for deletion-only or nonliteral rendering changes.

Run `pnpm --filter @achbit/client test:ui-design` for the Chromium fixture suite. It exercises shared disclosure placement and native keyboard behavior, model drafts, and the inline/Reader preview at several pane widths, font sizes and zoom levels. Set `UI_EVIDENCE_DIR` to retain geometry and screenshots at a chosen path. Compare against the affected interaction’s contract and use the screenshots to judge hierarchy, type and spacing.

For a native Windows check, build the same fixtures in the container (`pnpm --filter @achbit/client exec vite build --config tests/manual/vite.config.ts`). In PowerShell, set `$env:CHROMIUM_BIN` to the Chrome or Edge executable and run `node userspace/gui/tests/manual/interaction-check.mjs` from the checkout. The runner defaults to `chromium` on PATH and uses a temporary browser profile.
