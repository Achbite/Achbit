---
name: Frontend Design
description: Design or review frontend pages, reusable components and interactive previews, including layout, feedback and keyboard behavior.
---

# Frontend design

Identify the audience, the task, the content they see and the decision they need to make. Work from the user's direction and the target project's conventions. When several approaches fit, compare them on the same task and explain the tradeoff that matters to the user.

## Information hierarchy and boundaries

Make the current object, its state and the next useful action easy to find. Group facts people compare and actions they perform together. Keep read-only information visually distinct from commands. For example, a settings page can align related values for scanning, group commands by purpose and show a result beside the action that produced it. An editor may benefit from keeping a single action beside the value it changes.

**Grouping · 分组 / divider · 分割线 / separator · 分隔线.** Try the grouping with headings, alignment and spacing. A separator earns its place when it clarifies a boundary people otherwise miss, distinguishes dense adjacent records or marks an interactive split. Compare representative content at the available widths. Preserve focus indication and control boundaries. For an adjustable splitter, check keyboard operation, size limits and feedback about the current position.

Choose density, typography, color, imagery and motion to fit the audience, content, platform and design system. Verify that the hierarchy survives longer labels, larger text and changes in contrast. Localize explanations for the reader. Preserve recognizable product names, technical terms and identifiers where they aid recognition or lookup. Keep stored values stable across languages.

## Choose an interaction

- For a simple edit, keep the draft, save, cancel and any correction with its object. Explain the scope of changes that affect other work or shared defaults before commitment. Preserve unsaved work through navigation and reload.
- For a disclosure, keep the trigger and revealed content visually related. Preserve the selection and reading position as content loads. For sustained reading or comparison, choose a surface that keeps the source easy to return to.
- For a long view, identify what owns scrolling, size, overflow and focus. Check wide content inside a narrow pane. For a moving history, test incoming results while reading older items, continuation in each supported direction and return to the selection.
- For a choice, show the value and scope of the selection. Use a menu for commands, a value control for settings and a preview when seeing the effect helps the decision.

## Reusable components and state

Look up the interaction by purpose in the project's component library. Reuse a suitable control or compose its existing variants. When callers share a missing behavior, define it once with explicit inputs, events, ownership and accessible names. Keep visual states, focus behavior and hit targets with the control. Let each feature supply its data, labels and actions. Check each instance's selection and draft independently.

Choose an editable template when consumers own future changes, a shared component when fixes should reach all callers, or an extension point when the host supports runtime additions. For extensions, follow the host contract for stable identity, activation, permissions, disposal and recovery. Check authorization where the action executes. Verify an action on the mounted instance.

Associate asynchronous work with the object, revision and request that started it. Present the state confirmed by its owner, including waiting for input, cancellation and completion. Preserve recoverable edits and offer a safe next step on failure. Check a late reply after an edit or navigation.

## Interaction and notification lookup

Choose feedback by consequence, duration and whether the user needs to act. A visible change may already convey success. For an invisible result such as copying, a brief confirmation near the command can help. Use these terms to find the matching interaction in the target system.

| Pattern and search terms | When it helps | Behavior to verify |
| --- | --- | --- |
| Tooltip · 工具提示 | A short explanation for a trigger. | Hover and keyboard focus reveal the text. The pointer can reach it, Escape dismisses it and focus stays on the trigger. Use a popover for links or controls. |
| Popover · 锚定浮层 / contextual help | Related actions or interactive help near an object. | Keep it reachable at pane edges. Check focus, dismissal and return to the opener. |
| Coachmark · 引导提示 / onboarding | A timely introduction to an unfamiliar feature. | Identify the actual entry point, eligible audience, feature availability and repeat policy. Check dismissal, return visits and upgrades across versions. |
| Inline feedback · 行内反馈 / field error | Validation, a save result or a recoverable error. | Keep the result associated with its field. Preserve the draft and announce changes while focus stays with the user. |
| Toast · 轻提示 / snackbar | A short event people can recover elsewhere. | Keep input visible and focus with the current task. Allow time to read, pause during interaction, combine bursts and keep important actions available after dismissal. |
| Banner · 横幅 / inline notification | A continuing condition affecting a page or section. | Show scope and next steps. Distinguish dismissing the message from resolving the condition. |
| Status · 状态 / progress / alert · 警示 | An operation in progress or an urgent change. | Announce meaningful changes once. Use polite updates for routine status and an alert for urgent interruptions. Pair color with another cue. |
| Dialog · 对话框 / alert dialog | A focused task or consequential decision. | Name the object and consequences. Start destructive confirmations on a safe control, contain focus in a modal and restore it on close. Check nested dismissal. |
| System notification · 系统通知 | A background event relevant while the user is elsewhere. | Respect preferences, coordinate with in-app feedback and return to the affected object. |

## Preview and verify

For a redesign, compare alternatives in the same starting state with representative data. Choose a preview that shows the interaction at its natural scale. For a shared control, check both its isolated states and a real caller. Distinguish simulated events from changes to live data.

Exercise the normal entry point and the boundary most likely to alter the result. Examples include keyboard navigation, localized text, a narrow pane, reduced motion, IME composition, delayed media and a failed save. For startup changes, check the first meaningful action and its follow-up. For native interactions, test on the target platform.

Report the observed behavior, the surface you inspected and any remaining uncertainty. Relevant references include [WCAG 2.2](https://www.w3.org/TR/WCAG22/), the [WAI-ARIA tooltip draft](https://www.w3.org/WAI/ARIA/apg/patterns/tooltip/), [dialog guidance](https://www.w3.org/WAI/ARIA/apg/patterns/dialog-modal/) and [Carbon notifications](https://carbondesignsystem.com/components/notification/usage/).
