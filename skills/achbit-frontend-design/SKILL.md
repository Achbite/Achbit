---
name: Frontend Design
description: Design or review frontend pages, reusable components and interactive previews, including layout, feedback and keyboard behavior.
---

# Frontend design

Start from the user's task, audience, content and input environment. Follow their requested direction and applicable user-provided Skills within the target project's contracts and the permissions granted. Read a nearby production screen, its component library and its design tokens when they exist.

## Visual hierarchy and containers

On first entry, show the active object, its current state and the next action. Open a destination directly and edit a single value in place. Keep the draft, save, cancel and any error with that item. A routine move can finish in the destination menu. If a move affects other work or its impact is unknown, explain the consequences and ask for confirmation.

Use reading order, typography, spacing, contrast and alignment to make the primary task recognizable. Choose imagery, icons, density and motion for the content, audience and available pane. For a redesign, explain a meaningful departure from the surrounding visual language.

Place a disclosure trigger at the start of its row with the count beside its label. Reveal details directly below, aligned to the label or indented one level. Keep the result, error and retry with the item and preserve the reader's position. In an overview, reveal a message and its execution detail on demand, keeping the selected object identifiable. Use a stable reader or side pane for sustained reading or simultaneous comparison, with a path back to the selection.

Group related settings by task, scope or dependency. For repeated roles, use shared column labels and one row per role. Keep a short, left-aligned hint under a field when its scope, cost or activation time could change the user's choice. Show a sample for a visual preference and label plotted values and units. Put background explanations in accessible on-demand help and remove copy that repeats a label. Align peer actions and let them wrap in reading order.

Identify which container controls size, scrolling, overflow and focus. A sidebar, split reader or dialog can change the available width while the window stays the same. Keep a wide table or long code block scrollable within its own bounds. Verify that nearby controls retain their position and hit area.

**Keep history navigable.** For filtered or paged views, define the initial position and available directions. Use the source’s continuation signal. Check a new result arriving while the user is reading older items and preserve their return path.

## Components and state

A menu invokes commands. A select commits a value. Look up the interaction in the project's component catalog before choosing its appearance. Start with an existing public export, props or variant. Compose controls locally when only content, placement or callbacks differ. When several callers need behavior the catalog cannot express, register the shared implementation once at its existing entry point. Document its purpose, typed inputs, events, state owner and any control it composes.

Shared controls own geometry, tokens and interaction states. Preserve native props, refs, hit targets, focus and accessible names on the control that receives input. The feature supplies localized labels, data and actions. Each instance owns its draft and selection unless the feature shares them explicitly. Page templates and reusable patterns can accept controls or content directly.

A source template gives its consumer an editable copy. A package delivers shared changes on upgrade. For extensions installed after build, use the published runtime slot and its stable ID, input and action contract, ownership, disposal and recovery behavior. Check permission where the action executes. If the project has diagnostic markers, put them on the mounted instance. Verify that a registered extension activates, renders and performs its action in the target surface.

Bind async results to their originating object and request, including after navigation. Render pending, waiting for input and terminal outcomes from the owning protocol. When cancellation races completion, show the confirmed outcome. Retain recoverable drafts, explain which operation failed and offer retry when safe. Submit stable values independently of translated labels. Include pending edits and writes in the project's existing navigation or reload guard.

For a self-contained demonstration, put the interactive result alongside its explanation when the environment supports it. Use the host's scene navigation and supported quick adjustments. Choose a few meaningful parameters with real local effects. Keep a small component at its natural size. Use a full browser for actual navigation between pages.

**Make the affected scope clear.** A preview belongs to the edited object, its revision and the request. Invalidate stale results on edit. Show which settings affect only this item, future work or a shared default before committing a wider change.

## Interaction and notification lookup

Start with the user's task, the owner of the information and the consequence of missing it. Use these names to find the corresponding component and accessible behavior. Select a single primary surface for the same event.

| Pattern and search terms | Use and placement | Interaction and verification |
| --- | --- | --- |
| Tooltip · 工具提示 | Explain a short label or unfamiliar affordance adjacent to its trigger. | Hover and focus reveal it, Escape dismisses it, and focus stays on the trigger. A tooltip has no interactive content. |
| Popover · 锚定浮层 / contextual help | Explain an option with actions or a link, positioned by its control. | Keep the anchor visible, support keyboard entry and dismissal, return focus and check pane edges. |
| Coachmark · 引导提示 / onboarding | Teach an unfamiliar feature at a relevant moment. Point to the actual entry or show a way to reach it. | Explain the benefit and current state briefly. Decide the audience, repetition, dismissal and what happens on return. Protect work in progress. |
| Inline feedback · 行内反馈 / field error | Associate validation, save status, retry or a recoverable error with its object. | Keep drafts and the correction reachable. Announce changed status without moving focus. |
| Toast · 轻提示 / snackbar | A short event that remains recoverable elsewhere. A snackbar can offer a nonessential shortcut. | Avoid covering input or stealing focus. Provide enough time, pause when interacting, group bursts and keep important actions reachable after dismissal. |
| Banner · 横幅 / inline notification | A continuing condition affects a section, page or window. | Show its scope, next step and resolution. Remove it when the owner reports recovery. |
| Status · 状态 / progress / alert · 警示 | Communicate progress or time-sensitive change. Distinguish urgency from color. | Prefer polite status for routine updates. Reserve an assertive alert for information that must interrupt speech. Avoid repeated announcements. |
| Dialog · 对话框 / alert dialog | A focused decision or interruption with a material consequence. | Name the affected object, give an exit and a safe initial focus. Constrain focus only for a modal. |
| System notification · 系统通知 | Relevant background work finishes while the app is elsewhere. | Respect preferences. Navigate to the exact object on first activation. Prevent duplicate in-app and system delivery. |

Check the rendered result in both languages, a narrow pane, keyboard focus and reduced motion when relevant. Use the project's visual hierarchy and motion language. A visible state change often supplies sufficient feedback.

References for interaction details include the [WAI-ARIA tooltip draft](https://www.w3.org/WAI/ARIA/apg/patterns/tooltip/), [alert pattern](https://www.w3.org/WAI/ARIA/apg/patterns/alert/) and [Carbon notification guidance](https://carbondesignsystem.com/components/notification/usage/).

## Feedback and floating surfaces

Choose feedback from the affected object, the cost of missing it, its lifetime and whether a response is needed. A visible changed value can confirm success directly. Briefly confirm an invisible result such as copying beside its control. Keep recoverable errors at their field or item. Use a toast for a brief event recoverable elsewhere and a banner for a continuing condition in the relevant page or window. Preserve an outstanding decision until its owner records a response. Closing a notice only dismisses its presentation.

Use the theme's action color for links and its success token with text or a recognizable mark for completed work. Keep progress with the operation until it settles. Deliver background attention through the target platform's supported mechanism.

Use a tooltip for a short explanation available on hover and keyboard focus. Keep focus at the tooltip's anchor and let the pointer reach the help text. Keep interactive help and menus anchored to the opener, repositioning them at pane edges. For each surface, identify its host, focus policy and exit. A non-modal inspector keeps the work area reachable. For a focused decision, a dialog names the object, consequences and actions. Start a destructive confirmation on a safe control. Keep keyboard focus inside a modal while it is open and return it to the opener or a logical successor on close. Check nested dismissal, unsaved input and native stacking where they apply.

## Preview and accept a UI change

Start a design iteration from the existing screen with representative content, theme, pane width and reading position. Prefer an inline interactive preview where the host supports it. Use a named running package as the reference when the user specifies one. Compare an isolated control in its catalog and check how it behaves at a real call site.

After every UI change, enter through the normal route and visually inspect the rendered result. Capture the states that demonstrate the change, such as collapsed and expanded. Check alignment, reading order, hit targets, distance to the result and whether the next action is reachable. Inspect the first visible frame, transition and reduced-motion end state when motion changes. Preserve nearby controls unless their movement is part of the design.

Perform the action and check the result at the component or service that owns it. Exercise boundaries that matter to this change, such as keyboard dismissal, narrow width, long localized text, IME composition, a failed save, a stale response or a restored view. Announce status changes without moving focus. For native windows and menus, verify the target desktop and relevant first click or focus return. For a package delivery, refresh or reopen the named build and repeat the action.

Record the entry point, starting state, action, expected and observed results, surface, platform and any remaining verification. Link visual evidence and the relevant state observation. For shared-family migrations check representative states and existing callers against the last shipped version. Use the applicable accessibility criteria and exceptions, the platform's units for native targets and measured results for performance claims. Consult [WCAG 2.2](https://www.w3.org/TR/WCAG22/), [WAI-ARIA dialog guidance](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/), [Carbon notifications](https://www.carbondesignsystem.com/building-blocks/core/patterns/notifications) and [GOV.UK contribution criteria](https://design-system.service.gov.uk/community/contribution-criteria/) as applicable.

**Preserve the task across a faster first view.** Show a loading state until the current reading area is stable. Keep the user’s location through scrolling, delayed media and a return visit. Compare the first meaningful action and its follow-up with the working version. Measure visible feedback separately from a committed change.
