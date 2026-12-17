---
name: Code Simplification
description: Review code for correctness, test coverage, naming, structure, project style and maintainability. Identify redundant work and propose or implement behavior-preserving cleanup within the requested scope.
---

# Code simplification

## Review a change

Use the request and acceptance criteria to choose a real user action. Compare the first useful result and the next action with a known working baseline. For a broad review, map the requested scope and trace affected callers. Keep independent reviews read-only and leave acceptance to the task owner.

- Trace a success and a failure from the public entry point. Check error propagation, retries, cancellation and persistence where they affect behavior.
- Match each claim to a test or observed result. Look for missing boundary cases and assertions that can pass while the behavior is wrong.
- Read names in context. Check that variables convey their meaning, scope, identity and units, particularly for similar IDs, counts and states.
- Trace each decision to its owner, the state it updates and the consumers that rely on it.
- Compare with the project's nearby code, style guidance and established checks. Distinguish concrete risks from personal style preferences.
- Prefer clear names and structure. A short comment can explain a constraint or tradeoff a future maintainer could easily miss.

## Keep related behavior together

Consider a likely change. Which files, classes and components would it touch?

- Group code that changes for the same reason. Choose names for directories, files and types that make the owning responsibility easy to find.
- Keep a class or component's state and behavior together. Let peers depend on a small public interface so each can evolve independently.
- When a file grows, look for interleaved decisions with different lifecycles. A useful split lets a maintainer change or test one responsibility in isolation while keeping the main path easy to follow.

## Check language at the display boundary

- Keep interface labels, accessibility text and error summaries in the product's locale catalogs. Reuse keys with the same meaning. Check placeholders and fallback behavior across supported locales.
- Follow the target application's language conventions for diagnostics and shell output. Route on stable codes and structured fields. Preserve original errors, command output, user text and saved identifiers.
- Look for inline language branches, concatenated translations and decisions based on display text. Try a success and a failure in each affected language.

## Decide what can go

Search names and runtime identifiers across callers, dynamic registrations, configuration, stored data, platform variants and packaging. Use history to learn why a path exists. A test or example may be the only local consumer of a supported public interface. State what would break if the path disappeared.

Combine decisions when the inputs, authority, lifetime and failure behavior match. Remove repeated conversions or copies up to the next ownership boundary. Preserve the first meaningful error, the snapshot required for replay and the check that can detect an independent failure. Compare a shared helper or dependency with the code, exceptions and operating work it would replace.

## Check where the cost went

For each wait, identify the first consumer that needs the result. Separate visible, readable and actionable states. Count work after the initial response, including the first edit or request, navigation and cleanup. At slow calls, check locks, worker capacity and nested deadlines. Defer optional services only when consumers handle partial availability and failure.

On retry, reconcile the recorded result before repeating an operation with effects. Keep cancellation, completion and resource release distinct wherever a crash or an outstanding reader can separate them. Exercise the case most likely to expose a difference, such as a late response, a slow dependency or a restarted process.

## Make the review actionable

Rank findings by impact. Cite the file and line, trigger, effect and a focused remedy. Explain what a cleanup would remove, what still relies on it and how to verify the resulting behavior. Flag changes to public contracts, retention, dependencies or test coverage for the owner’s decision. Report assumptions, measured results and verification gaps, including when the review finds no defect.
