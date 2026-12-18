# Achbit runtime manual

Use this manual to find out how to use the running copy of Achbit, which limits apply, where to check an outcome and when a change takes effect. Follow the tool declarations for the current request and the results from the instance you are using. A guide describes a capability; it does not enable a tool or grant access to a file.

## Find a guide by task

| I want to… | Start here |
| --- | --- |
| Install or update Achbit, open a terminal client, or locate my data | [English](../distribution.md#english) · [简体中文](../distribution.md#简体中文) |
| Check whether a change needs a new request, a GUI reload or a rebuilt Host | [Updates and source builds](operations.md#updates) |
| Use tools, review permissions, follow a Plan or coordinate agents | [Product operations](operations.md) |
| Adjust tone, emoji, headings or detail in future replies | [Reply preferences](model-services.md#reply-preferences) |
| Choose a connection or model, check its context settings or read usage | [Connections, models and usage](model-services.md) · [Set up DeepSeek](deepseek.md) |
| Build and apply a team using installed executors | [Team templates](team-setup.md) |
| Configure Settings → Agent management, shared executors, reusable role templates or an external CLI | [External Agent setup and registration](external-agent-setup.md) |
| Choose a Shell or workspace, or understand a denied command | [Execution environments](execution-environments.md) |
| Start a background command, wait for it or cancel it | [Managed commands](managed-processes.md) |
| Reopen a saved conversation or find the result of a particular tool call | [Read a conversation in the GUI](conversation-reading.md) · [Query Session records](session-query.md) |
| Review a turn’s file edits, open an HTML version or read Shell output | [File changes](conversation-reading.md#reviewing-file-changes) · [HTML previews](interactive-previews.md#content-and-versions) · [Shell results](conversation-reading.md#folded-shell-results) |
| Set up a team or check an assignment | [Project collaboration](model-services.md#project-collaboration) |
| Start a chat from the desktop pet on macOS or Windows | [Composer pets](ui-plugins.md#composer-pets) |
| Create a document, deliver an existing file or show an interactive component | [Document delivery](document-delivery.md) · [Interactive previews](interactive-previews.md) |
| Design or review a page, component or preview within a project's own conventions | [Frontend Design Skill](../plugins/achbit-frontend-design/SKILL.md) |
| Choose a data access strategy, diagnose latency or plan recovery | [Backend Design Skill](../plugins/achbit-backend-design/SKILL.md) |
| Review duplication, dead code or a proposed simplification | [Code Simplification Skill](../plugins/achbit-code-simplification/SKILL.md) |
| Author or update a Skill on request | [Skill Creator](../plugins/achbit-skill-creator/SKILL.md) · [Templates](../plugins/achbit-skill-creator/references/templates.md) |
| Inspect a browser page or operate a desktop window | [Computer Use](computer-use.md) |
| Inspect or control an isolated Debug instance | [Debug control](debug-control.md) |
| Install or update a plugin, check its contract or replace a GUI region | [Install and verify a plugin](plugin-development.md) · [Plugin contracts](../plugins/README.md) · [Display plugins](ui-plugins.md) |

## Scope and language

Links above are relative to the installed Product guides directory (`productDocsPath`). In the product source checkout, the listed Skill entries are under `skills/<id>/SKILL.md`. Use the enabled registration in the current session for guidance. For development workflow, contribution rules and architecture decisions, use the development workspace's `AGENTS.md` and the product checkout's `docs/development.md`; these are not installed guides.

The bundled installation and everyday-use guide is available in English and Simplified Chinese. Agent, debugging and plugin technical references are maintained in English. The Chinese entry pages for [DeepSeek](deepseek.zh-CN.md) and [plugin contracts](../plugins/README.zh-CN.md) point to the English guides.
