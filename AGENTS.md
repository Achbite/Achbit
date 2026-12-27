# Achbit repository instructions

## Write for the next maintainer

- Keep the main path readable from the user action to its result. Name values for what they measure and when they apply, such as `estimatedInputTokens` and `contextWindowTokens`.
- Give each decision one owner. Keep related state and cleanup together. Extract a function for a distinct step and a file for a responsibility that can change independently.
- Follow the surrounding module's conventions and reuse its public interfaces. Prefer clear names and structure. A brief comment can clarify a non-obvious tradeoff without personal details, local paths or task IDs. Show observable success and failure cases in tests.

## Review and delivery

For every user-visible UI change, deliver a single [interactive HTML review](userspace/gui/AGENTS.md#interactive-ui-change-review) with a summary, components grouped by feature and paginated navigation. Include effects from shared styles, settings and behavior changes even when the edits live outside the GUI directory. Link the review in the handoff. [Test affected surfaces](userspace/gui/tests/fixtures/README.md) with mixed Chinese and English content.

Before preparing an issue, PR, review or closure comment, read [CONTRIBUTING.md](CONTRIBUTING.md) and the [agent reporting guide](docs/contributing/agent-report.md). Use the applicable English template even when a Skill or CLI supplies the body. Redact the final text and attachments locally before handing them to another agent or publishing them.

Triage and review use read-only access. State the evidence, verification gaps and any decision the maintainer needs to make. Only an authorized maintainer or triage agent may carry out a closure. Write public closure reasons in English.

Follow the [commit message convention](CONTRIBUTING.md#commit-messages) when a commit is requested. The [development guide](docs/development.md) covers checks and delivery. Follow any applicable directory instructions for the files you change.
