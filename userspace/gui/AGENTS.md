# GUI component management

These rules supplement the repository's parent `AGENTS.md`.

- Before adding a UI control, inspect `src/ui-components/index.ts` and its README. Reuse the catalog's existing component and variants first; compose it for a specialized use. Register genuinely new reusable controls in that same catalog rather than copying JSX/CSS or subclassing React components.
- Feature code imports registered primitives through `ui-components`. Implementation files inside that layer may directly compose each other. Preserve existing component identities, refs, accessibility, owner/action attributes and callback semantics.
- Primitive appearance belongs to the shared component styles and semantic tokens. Feature styles own placement and content layout. Keep localized labels and business decisions with the feature owner.
- Replaceable business regions continue to use `UiRegion` / `UiPluginRuntime`. The shared `config/ui/plugin-slots.json` owns public IDs and slot roles. `ui-plugins/slots.ts` derives frontend types and the built-in region list. Do not turn every DOM node into a plugin or expand a public slot interface without the required decision.
- `useUiOwner` is diagnostic identity, not a component factory or a state store. Do not add a parallel registry of mounted business state.
- Use the [framework layers and naming guide](src/ui-components/README.md#framework-layers-and-entry-points) to place a component, hook, container or extension at its owner.
- For a change to scrolling, feedback or nested surfaces, use the container and interaction contracts in [the component guide](src/ui-components/README.md#containers-and-feedback). Check the normal user action and the owning surface together.
- Use the command and its current state for Shell summaries in conversation and member history. Keep technical details in the expanded row and emphasize actions that need the user. Follow the [Shell tool row guide](src/ui-components/README.md#shell-calls-in-conversation-history).
- Keep GUI typechecks, builds and tests in the verified project development container. Preserve the existing behavior checks when moving native controls behind shared components.
- [Check UI changes with mixed Chinese and English text](tests/fixtures/README.md). Use the 50k sample for conversation content and exercise affected controls such as the file tree, Diff and composer directly.

## Interactive UI change review

For each UI delivery, including a single component, maintain one local, interactive HTML page in the task archive. The coordinating agent combines contributions and refreshes the same page after revisions.

- Start with counts of affected components, groups and verification results. Count each user-facing component once, including affected consumers of shared changes. Derive the totals, group counts and pages from the same list. Separate earlier work and proposals from newly applied changes.
- Group by feature. Provide a clickable component index, visible page position, previous and next controls, and keyboard navigation that respects focused controls. Preserve the chosen group while paging and keep the index usable on narrow screens.
- For each component, explain the visible change and give a short action to try. Allow comparison of the previous and current states with matching content and settings. For additions or removals show the affected flow. Prefer the actual component with isolated sample data. Label simulated behavior and any native-only or unverified states. Keep the review free of private content and live side effects.
- Before handing off, open the HTML, reconcile the list with the actual UI changes, exercise every page and its relevant interactions, and check applicable themes, languages, keyboard focus and narrow layouts. Report verification limits and link the HTML directly. Screenshots and code diffs supplement the interactive review. Verify the product through its normal entry points separately.
