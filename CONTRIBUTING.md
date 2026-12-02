# Contributing to Achbit

**Issues and pull requests that do not meet the applicable contribution requirements will be rejected and closed immediately.** An authorized maintainer or triage agent gives the reason in English and identifies the missing requirement.

## Issues and pull requests

Write public issue and PR titles and bodies in English. Choose **Bug report** or **Feature request or proposal** in the [issue chooser](https://github.com/Achbite/Achbit/issues/new/choose). When opening a PR, fill in the [pull request template](.github/pull_request_template.md). If your CLI, API client or Skill supplies the body directly, use the same [reporting template and examples](docs/contributing/agent-report.md).

- **Bug report.** Give the affected entry point, version or platform, reproduction steps or known trigger, actual result and expected result. A short redacted error and an observed frequency can help with intermittent failures.
- **Feature request.** Describe who needs the change, the current limitation, and an observable example of success.
- **Pull request.** Link the issue or explain the problem, describe what changed and why, and report what you actually verified. For a check you could not run, state the gap and the reason. When a change only partly resolves an issue, link it and identify what remains.

Remove credentials, signed links, personal data and private paths before sharing text, diffs, screenshots or attachments. Use synthetic inputs or a short redacted excerpt. If the report itself is sensitive, obtain the private reporting route from a maintainer before sharing details. Agents follow the project's [assignment and review rules](docs/contributing/agent-report.md#assignment-review-and-authority).

## Commit messages

Keep each commit focused on one change a reviewer can understand and revert on its own. Include the implementation, related regression tests and documentation together when they describe that change. Review the staged diff before committing.

Use `type(scope): summary` or `type: summary`. Pick a short lowercase type such as `feat`, `fix`, `docs`, `test`, `refactor`, `perf`, `build`, `ci` or `chore`. Use a familiar lowercase scope for an affected area such as `cli`, `session` or `kernel`. The summary may be English or Chinese. Begin with an action, describe the effect, and omit the final period.

```text
fix(cli): distinguish a saved PATH entry from the active PATH
docs: explain how to resume a conversation
```

When the subject alone cannot explain a change, leave a blank line and describe the reason or compatibility impact. For a breaking public change, mark the subject with `!` before the colon or add a `BREAKING CHANGE:` footer. Explain what users need to update. Use a plain issue reference for related work. Reserve a closing keyword such as `Fixes #123` for a PR that fully resolves the issue when merged into the default branch. [Conventional Commits](https://www.conventionalcommits.org/en/v1.0.0/) · [GitHub issue linking](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/linking-a-pull-request-to-an-issue)

For the development container, registered checks and release procedure, see [Development and validation](docs/development.md).
