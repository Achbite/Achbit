---
name: Code Simplification
description: Review code for correctness, test coverage, naming, structure, project style and maintainability. Identify redundant work and propose or implement behavior-preserving cleanup within the requested scope.
---

# Code simplification

## Review a change

For an independent review, inspect only the authorized change and its callers. Use the original request and acceptance criteria to choose concrete cases. Keep the review read-only. Leave acceptance and follow-up assignments to the task owner.

- Trace a success and a failure from the public entry point. Check error propagation, retries, cancellation and persistence where they affect behavior.
- Match each claim to a test or observed result. Look for missing boundary cases and assertions that can pass while the behavior is wrong.
- Read names in context. Check that variables convey their meaning, scope, identity and units, particularly for similar IDs, counts and states.
- Find which module owns each decision. Flag duplicated rules, hidden side effects and dependencies that make the next change harder to verify.
- Compare with the project's nearby code, style guidance and established checks. Distinguish concrete risks from personal style preferences.

Lead with findings ordered by impact. For each, cite a file and line, the triggering condition, the observed or likely effect and a focused remedy. Identify assumptions, unverified paths and test gaps. If no issue is demonstrated, state what you checked and what remains unverified.

## Check language at the display boundary

- Keep GUI and TUI labels, accessibility text and error summaries in the product's locale catalogs. Reuse existing keys with the same meaning. Check both locales, matching placeholders and fallback behavior.
- Keep machine-facing diagnostics and default Shell messages in English. Route on stable codes and structured fields. Preserve the original error, command output, user text, saved identifiers and input aliases.
- Look for inline language branches, concatenated translations and decisions based on display text. Verify a real success and failure in each supported language.

## Follow a real action

Choose a user action, its first useful result and what must still work next. Compare with a named working baseline. Find who produces the result, who stores it, which consumers rely on it and who handles an interruption. Keep review requests read-only. For a broad review map the full scope, then follow the largest changed paths and the callers they affect.

## Decide what can go

Search names and runtime identifiers across callers, dynamic registrations, configuration, stored data, platform variants and packaging. Use history to learn why a path exists. A test or example may be the only local consumer of a supported public interface. State what would break if the path disappeared.

Combine decisions when the inputs, authority, lifetime and failure behavior match. Remove repeated conversions or copies up to the next ownership boundary. Preserve the first meaningful error, the snapshot required for replay and the check that can detect an independent failure. Compare a shared helper or dependency with the code, exceptions and operating work it would replace.

## Check where the cost went

For each wait, identify the first consumer that needs the result. Separate visible, readable and actionable states. Count work after the initial response, including the first edit or request, navigation and cleanup. At slow calls, check locks, worker capacity and nested deadlines. Defer optional services only when consumers handle partial availability and failure.

On retry, reconcile the recorded result before repeating an operation with effects. Keep cancellation, completion and resource release distinct wherever a crash or an outstanding reader can separate them. Exercise the case most likely to expose a difference, such as a late response, a slow dependency or a restarted process.

## Make the review actionable

Rank defects by impact. For each proposed cleanup show the relevant call sites, what disappears, the strongest reason to retain it and how to verify the surviving behavior. Flag changes to public contracts, retention, dependencies or test coverage for the owner’s decision. For an approved change, compare the same action before and after, including a failure path. Report measured effects and outstanding checks.
