---
name: Frontend Design
description: Design or review frontend pages, reusable components and interactive previews, including layout, feedback and keyboard behavior. 前端页面、组件与交互预览设计。
---

# Frontend design

Start from the user's task, audience, content and input environment. Follow their requested direction and applicable user-provided Skills within the target project's contracts and the permissions granted. Read a nearby production screen, its component library and its design tokens when they exist.

## Visual hierarchy and containers

On first entry, show which object is active, its current state and the action the user can take. Keep the effective value, constraints, failure recovery and consequential choices at the point where they affect the task. Use labelled disclosure or contextual help for background and diagnostics. Preserve simultaneous views when the user needs to compare them. Choose density for the task and available pane.

Use reading order, typography, spacing, contrast and alignment to make the primary task recognizable. Choose meaningful imagery, icons and motion for the content and audience. Keep labels and explanations where they help someone decide or act. For a redesign, explain the meaningful departure from the surrounding visual language.

Identify the container that actually determines the available space. Name the owner of sizing, overflow, scrolling and focus. A sidebar, split reader or dialog can change a component's width while the window stays the same. Let a wide table or long code block scroll within its intended bounds. Verify surrounding controls retain their position and hit area.

## Components and state

Match the interaction before matching its appearance. A menu invokes commands. A select commits a value. Start with content and existing props, then a semantic variant, children or slots, and a feature wrapper. When callers need the same behavior, publish a shared family through the project's existing entry point and catalog. Shared components use tokens and interaction primitives. Reusable patterns and page templates receive feature content and callbacks. A page can use whichever of these it needs directly. Preserve native props, refs, events and accessible names. Each instance keeps its own draft and selection unless its owner explicitly shares them.

Import a shared implementation from its public entry point. Use a component catalog and representative states to find and review it. Copies generated from a source template have their own update path. Consumers of a versioned package receive changes when they upgrade. Use a runtime registry when the implementation is selected by ID from extensions that may arrive after build. Define its stable ID, validated inputs, instance scope, disposal and failure recovery. Check permission at the operation that uses it.

The feature owns data, labels and operations. Bind an async result to the object and request that started it, even after navigation. Display pending, waiting for input and terminal outcomes from the actual protocol. If a cancellation races completion, show the outcome confirmed by the executor. Explain what an error affected, whether the draft was retained and which recovery is possible. Offer retry when the operation can safely be repeated. Keep translated labels separate from submitted values and register pending edits or writes with an existing navigation or reload guard when applicable.

For a self-contained demonstration, put the interactive result alongside the explanation when the environment supports it. Let the host supply scene navigation and quick adjustments via its documented authoring format. Design a few meaningful parameters and their actual local effects for this work. Distinguish switching scenes, stepping within a scene and changing a parameter; keep a single small component at its natural size. Use a full browser when the task requires the real application or navigation between URLs.

## Feedback and floating surfaces

Choose the surface from the affected object, the cost of missing the message, its lifetime, whether a response is required and where the user is working. Choose status semantics independently. The success mark on a completed task can use the success token while a link to release notes uses the ordinary action token. Pair color with visible text or a recognizable shape.

- Explain a control with a short description or tooltip. Make pointer-triggered additional content reachable by pointer, keyboard help available on focus and dismissal predictable. Put interactive help in a popover appropriate to its contents.
- Put field errors, retry actions and item-specific confirmations next to their owner. A toast or snackbar suits a brief outcome that can be recovered elsewhere. Keep an ongoing condition or announcement on an appropriate page or window surface.
- Keep progress with the operation until it settles. Explain a consequential choice in a dialog when the user must respond. Deliver background attention through the target platform's applicable mechanism.
- For each floating surface, identify its anchor, rendering host, collision behavior, focus policy and exit. Apply the keyboard and dismissal contract for that pattern. A tooltip leaves focus at its anchor. A non-modal inspector preserves access to the work area. A modal dialog directs focus inside and returns it to a logical target on close. Check a nested selector, unsaved input and the applicable desktop or web stacking context. Let the user reach and finish any time-sensitive action.

## Review the experience

Use a component preview to compare an isolated interaction, the assembled application for its relationship with neighbors, and the actual platform for native windows or menus. Select a useful preview or file format supported by the target environment.

Use visual hierarchy and a single purposeful transition to explain a change of state. Provide its full meaning at rest and with reduced motion. Choose timing and queue capacity for the actual interaction. Distinguish platform and accessibility requirements, a chosen design system's conventions, and local defaults that may be adjusted after testing.

Exercise the action with representative content. Check the boundaries affected by the change, such as a narrow pane, long localized text, larger type, nested overlays, IME composition, delayed replies, rich content or restored views. Verify the selected object, what is actually visible, and the next action the user can take. Distinguish accepted input, committed state and visible output. Exercise relevant control, data and workflow states, including keyboard focus, an empty filter result, partial failure or a delayed response when reachable. Announce status changes without moving focus. Record what was checked on the target surface.

When changing a shared family, document the task, props, events and affected callers. Exercise the states that can change a decision. For a migration, compare the last shipped version and working tree, then check unchanged callers for the same behavior. For Web accessibility, use the applicable WCAG criteria and their exceptions. Test the actual target, keyboard focus and focus return if the opener disappears. Use the platform's own units for native targets. Measure performance in a representative view when a performance claim matters.

See [WCAG 2.2](https://www.w3.org/TR/WCAG22/), [WAI-ARIA dialog guidance](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/), [Carbon notifications](https://carbondesignsystem.com/patterns/notification-pattern/) and [GOV.UK contribution criteria](https://design-system.service.gov.uk/community/contribution-criteria/).
