---
name: Skill Creator
description: Create or update a Skill on explicit request. Choose a reusable scope, write the guidance and verify triggers, examples and references.
---

# Skill Creator

Help the reader make useful decisions and take the next action. Shape each Skill around its purpose, applicable context and the knowledge worth reusing. Use concise, positive guidance with enough detail to apply it.

## User-directed invocation

Use this workflow when the user asks to create, revise or review a Skill. For a review, return findings or a proposed draft. For a requested change, preserve existing decisions and unrelated work. A selected or inherited plugin supplies context. It does not authorize a new Skill, installation, publication or unrelated configuration changes.

## Start from the goal

Read the requested outcome and relevant existing Skills. Identify the audience, recurring decision or task, and available material such as project code, agreed choices or documented experience. Infer routine details from that context; ask about missing choices when they materially change the result.

Choose between extending an existing section and creating a focused Skill. Keep related guidance with its current owner when that makes it easier to discover and maintain.

Match the requested stage. For a review draft, present the proposed files and leave application to other Skills and installation for the user's decision. For an approved update, edit the agreed scope and preserve surrounding content.

## Language and bilingual delivery

Write the Skill and its supporting prose in the language the user specifies. An explicit language choice takes precedence over template language or project defaults. When no language is specified, use the user's usual language established by their preference or conversation; ask briefly if that preference is unclear.

Keep established names, search terms and exact technical vocabulary recognizable in translated prose. For example, a Chinese description can use Skill Creator and token directly. Determine the delivery language from the user’s request, independently of the terms in the text.

When the requested language differs from the user's usual language, deliver the requested-language Skill together with a complete bilingual comparison in the requested and usual languages. Align corresponding sections and include the guidance, examples and supporting references being delivered. Preserve the same public identifiers, commands, paths, placeholders and protocol fields across translations. Present the comparison as review material alongside the requested-language Skill package.

When the requested language matches the user's usual language, provide that version directly. Adapt template headings, explanatory placeholders and descriptions to the selected language while preserving the Skill format.

## Choose purpose and scope

| Primary purpose | What to capture | Useful structure |
| --- | --- | --- |
| Experience | Lessons distilled from encountered problems and useful solutions. | Situation → boundary condition → cause or mechanism → suggested approach → expected behavior. |
| Design | General design approaches and product directions agreed with the user. | Goal → principles → agreed direction → responsibilities and composition → tradeoffs → maintenance triggers. |
| Workflow | Guidance for completing a recurring operation. | Goal → necessary inputs → steps → results and meaningful branches → maintenance triggers. |

Choose the scope separately: **general** guidance transfers across projects; **project-specific** guidance names the product's owners, interfaces and agreed choices. A Skill may combine purposes, with a clear primary purpose and supporting references. For example, a UI design Skill can link to experience-based interaction checks.

Purpose and scope guide the writing. Express them in the introduction using the target system's existing Skill format. Read the relevant section of [templates](references/templates.md) as a starting point and adapt its headings to the material.

## Turn material into guidance

1. **Find the reusable part.** Explain the condition, mechanism or choice that helps a future task. Use source entrypoints for implementation detail and task records for dates, revision IDs, measurements and individual outcomes.
2. **Separate proposals from decisions.** Present a candidate route as a proposal with its tradeoffs. Incorporate product choices as the agreed direction after the user confirms them. Describe reusable experience at the scope supported by the source material.
3. **Organize for discovery.** Give the Skill a clear name and a description explaining its capability and when to use it. Keep essential guidance in `SKILL.md` and link to detailed examples, project mappings or templates.
4. **Write the helpful action.** Say what to use, where the responsibility belongs, why the approach helps and when to adjust it. Keep interface names, permission scope and activation timing precise when they affect the task.
5. **Review with a representative use.** Read the draft against an ordinary task and a relevant boundary case. Check whether the reader can choose an approach and act on it. Present uncertainties or product choices for review at their actual scope.

## Make the guidance useful

State the condition, useful action and expected result together. In a general design Skill, explain how to choose among approaches and identify the tradeoffs. Label examples as examples. Keep a particular product’s palette, layout conventions, framework and deployment choices in its project guidance. Reserve firm requirements for real constraints such as accessibility, authorization and data integrity. Retain distinctions that change the decision or recovery path. Use placeholders for credentials, private paths and session IDs throughout the Skill, its references and translations.

## Reuse boundary lessons

For a boundary that changes the outcome, this format can help document the case.

**Interaction or operation type → Starting state and action → Boundary condition → Expected behavior → Observed result**

Keep reusable conditions, recommendations and expected behavior in the Skill. Keep observations in the task record. See the [boundary example](references/templates.md#boundary-review-example) for a compact starting point.

## Review the result

- Try a matching request, a similar request that should not trigger the Skill, and one failure or boundary case. Check whether the first paragraph and metadata lead to the right choice. For example, “create a release checklist Skill” requests authoring. “Review my release” requests the review itself.
- Resolve each relative link from its containing file. Read the references from the proposed package, including nested paths. Check that the target loader accepts the metadata and the intended language. Keep identifiers stable across translations.
- For an update, compare old and new choices. Remove stale duplication while retaining conditions, useful examples and the initial error. Keep decisions requiring confirmation distinct from implementation steps.
- Distinguish a static check from a trial through the target application. When installation is requested, verify discovery, selection and access to at least one linked resource in that environment.

## Package and hand off

Use the front matter supported by the target system in `SKILL.md`. Achbit uses `name` and `description`. Keep supporting references in the same package and link them relatively. Author with the existing file tools, and use the product's plugin-management workflow when installation or update is requested.

Follow the language and bilingual delivery guidance above. Explain the chosen purpose and scope, and highlight any remaining product decisions. Report source authoring and installed availability separately. For a review-only request, deliver the draft for review.
