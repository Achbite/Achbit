<h1 align="center"><img src="assets/readme/achbit-loop.jpg" alt="Achbit · Agent Loop, plugins and teams" width="100%"></h1>

<p align="center">
  <a href="https://github.com/Achbite/Achbit/releases"><strong>Download</strong></a> ·
  <a href="#quick-start">Start</a> ·
  <a href="assets/readme/walkthrough-en.mp4">41s demo</a> ·
  <a href="README.zh-CN.md" lang="zh-CN">中文</a>
</p>

**Achbit is a local-first coding agent.** Read code, edit files, and run commands in the terminal. Pick up the same conversation on the desktop to try the result. Choose your model, bring in a plugin for a specific task, or ask another agent for an independent review.

## One checklist, four tasks

Check two boxes in the [launch checklist](examples/launch-checklist/README.md), then filter by **Completed**. Should the progress bar stay at **50%** or jump to **100%**?

[![Check Build and Verify in the inline preview, then select Completed. Two tasks remain visible and progress stays at 2 / 4 and 50%.](assets/readme/loop-en.gif)](assets/readme/loop-en.gif)

[01 Agent Loop](#agent-loop) → [02 Plugins](#plugins) → [03 Team](#collaboration)

Recorded with scripted local model replies. Achbit read the source, wrote files, and dispatched tasks in an isolated project with workspace writes and delegation enabled.

## Quick start

1. [Download the desktop app](https://github.com/Achbite/Achbit/releases). Open **Settings → Models & services** and connect an API, local Ollama, or a supported subscription. [Set up DeepSeek](docs/product/deepseek.md) · [Choose a model](docs/product/model-services.md)
2. Pick a project folder and model. To follow along, open `examples/launch-checklist` from this repository. It runs without a server.
3. Start with a question you can verify in the code.

> Read `index.html`. What denominator does the progress bar use when I switch to Completed? Cite the relevant code and give me three steps to check it. Leave the files unchanged.

<details>
<summary>Installation and updates · macOS, Windows, Linux</summary>

- **macOS on Apple Silicon** — Install the `.pkg` and open `~/Applications/Achbit.app`, or open `Achbit.app` from the portable archive.
- **Windows x64** — Run Setup, or open `Achbit.exe` from the extracted portable ZIP.
- **Linux desktop** — Run the executable `.AppImage` for your architecture, or extract the `.tar.gz` archive and run `./Achbit`.
- **Linux CLI and SSH Host** — For a server without a desktop, download the [minimal archive](docs/distribution.md#linux-cli-and-ssh-host) for x64 or arm64 and its `.sha256` file. It requires glibc 2.28+ and an external Node.js runtime. Run `./achbit-cli --check-env` after extraction.

Desktop packages include the runtime. See the [installation guide](docs/distribution.md) for system dependencies, updates, and available architectures. Upgrading from before 0.6.61 leaves earlier data and credentials in place without importing them automatically. See [data directories](docs/distribution.md#product-identity-and-data-directories).

</details>

## Agent Loop

**Each session runs one Agent Loop.** The CLI, TUI, and desktop app share the conversation and tool history when connected to the same Host.

For the progress question, [Session](userspace/session-core) sends the model your request and the available tools. When the model asks to read `index.html`, the [Kernel](crates/achbit-kernel-runtime) checks permissions, reads the file, and records the result. Session returns the code to the model so it can explain [`count / tasks.length`](examples/launch-checklist/index.html#L43) or continue with a preview. You can inspect actions that need approval or cancel the run.

Once a task finishes, use `/focus <topic>` to summarize earlier work around your next question. The original messages remain available. [Context limits and summaries](docs/product/model-services.md#context-management)

| Loop mode | When to use it | Available tools |
| --- | --- | --- |
| **Minimal** | Read code, edit a formula, run tests | Read, the platform Shell, Edit, Write |
| **Full** | Try a preview, deliver a document, assign a review | Core tools plus planning, plugins, and delegation as configured |

**The answer is 50%.** Filtering changes the visible rows. The denominator stays at four. To try it, ask “Keep the original file intact and make a separate preview I can use in your reply.” Check two boxes in the [interactive preview](docs/product/interactive-previews.md) and switch filters. The count stays at `2 / 4`.

<details>
<summary>Run in a terminal · minimal chat, one-shot question, full-screen TUI</summary>

With a model configured, run any one of these commands in your project directory.

```sh
achbit --minimal -C .
achbit --minimal ask "Explain how this project works" -C .
achbit-tui -C .
```

`--minimal` applies `/simloop` before a new session’s first task. In an existing session, use `/simloop` to switch and `/fullloop` to restore the original configuration. Existing permissions and limits still apply. All three interfaces use the Host’s saved model connections. In the TUI, use `/sessions` to resume and `/model` to pick a model.

**Choose a saved profile and set up your PATH**

Run `achbit-cli connections` and use the saved profile ID in `achbit-cli --model <profile-id> chat -C .`.

If your shell cannot find `achbit` after installing the macOS PKG, run `~/.local/bin/achbit path install --shell zsh` and open a new terminal. Windows Setup registers the user PATH. Check the current shell and saved registration with `achbit path status`. Undo registration with `achbit path remove`.

</details>

## Plugins

**Turn the check into a file.** Type `@` in the composer, select **Documents** from the suggestions, and ask “Save the three acceptance steps to checklist.md.” Open the file in **Outputs** and expand the execution details to inspect the write.

<details>
<summary>Watch · 9s from picking a plugin to opening checklist.md</summary>

[![Choose Documents, name the file, and open checklist.md to read the three acceptance steps.](assets/readme/plugins-en.gif)](assets/readme/plugins-en.gif)

</details>

- **Choose a capability.** Check the source and license in **Settings → Plugins → Marketplace**. Under **All**, import a ZIP, directory, or manifest. [Public plugin directory](https://github.com/Achbite/achbit-plugins)
- **Load tools on demand.** The agent can use `plugin.search` to find enabled capabilities and `plugin.activate` to prepare tools for the next model request. Tool calls still go through permission checks.
- **Build an extension.** Put instructions in `SKILL.md`, run operations through a CLI tool or hosted service, and display results with a UI plugin. Configure MCP servers separately. [Plugin contracts](docs/plugins/README.md) · [UI extensions](docs/product/ui-plugins.md)

## Collaboration

For **a second opinion**, ask the main agent to delegate a check to a subagent. For ongoing work, choose **Team** (experimental) in the sidebar. The main chat stays open. Projects can reuse team templates. Each main conversation has its own members, assignments, and conversation bus.

1. On the **Project collaboration** card, select **Open project collaboration**. Open **…** beside **Session members**. Under **Organization and dependencies**, expand **Manage team**. Choose **Add member** and create a tester using the built-in Achbit runner.
2. In **Collaboration management**, choose **Assign task**. Try “Read index.html independently. Give me steps to reproduce the filter behavior and the expected result.”
3. Follow the handoff in **Conversation bus**. Open the tester’s conversation and expand the execution details to see what they read and delivered. Return to the main conversation to review the work.

<details>
<summary>Watch · 14s from adding a tester to reading their report</summary>

[![Add a tester, assign an independent check, follow the handoff on the conversation bus, and inspect the tester’s file read](assets/readme/team-en.gif)](assets/readme/team-en.gif)

</details>

To use [Codex CLI, DeepSeek Harness, or Pi](docs/product/external-agent-setup.md), open **Settings → Agent management → Add external Agent**.

## Explore further

- **Test what survives a reload.** Pick a model with image input. Use the [example prompt](examples/launch-checklist/prompt.en.txt) to open the original `index.html` in the built-in browser, try the filter, reload, and capture the saved selections. [Computer Use](docs/product/computer-use.md) · [Chrome](plugins/chrome-devtools/README.md)
- **Resume earlier work.** Search past requests, branch from an answer, or annotate a passage or part of a page in place. [Reading and annotations](docs/product/conversation-reading.md) · [Cross-session retrieval](docs/product/session-query.md)
- **Review edits.** Choose **View changes** below a reply to compare files and jump between edits. Choose **Inline** or **Side by side** in **Settings → Files & preview → Diff layout**. [File changes](docs/product/conversation-reading.md#reviewing-file-changes)
- **Manage local data.** Scan disk usage and manage archives and memory in **Settings → Data & storage**. Project files and conversation records stay on your machine. Prompts, selected context, and images go to your chosen model service. Connected tools may contact external services. [Execution environments and permissions](docs/product/execution-environments.md)

[Product guides](docs/product/README.md) · [More examples](examples/README.md) · [Contributing](CONTRIBUTING.md)

## Build from source

Already have the app? [Quick start](#quick-start) covers connecting a model and opening a project.

<details>
<summary>Development environment, build commands, and required checks</summary>

Install Git, GNU Make and Docker with Buildx. Start Docker in Linux container mode. On Windows, run the commands in a WSL2 terminal with Docker integration. On macOS, the host build bridge also needs Python 3.

Clone the development branch and open the shell from the checkout root.

```sh
git clone --branch Achbite-dev https://github.com/Achbite/Achbit.git
cd Achbit
make shell
```

`make shell` checks the host, builds the image on first use and opens `/workspace`. It installs Rust, Node.js and pnpm in the image. Run the same command to return. For startup problems, use `make docker-check` on the host. If port 31246 is busy, try `make shell ACHBIT_HOST_PORT=31346`.

Run the [required checks](docs/development.md#checks) inside the container.

```sh
bash ./test.sh required
```

To build the local app, run `bash ./build.sh` in the container and open the result under `bin/` on the host. Before the first native macOS build on Apple Silicon, install Xcode Command Line Tools, the repository's Rust toolchain and Node.js (`^20.19.0`, `^22.12.0` or `>=23`) with its license on the Mac. For custom locations, export `ACHBIT_MACOS_NODE_BIN` and `ACHBIT_MACOS_NODE_LICENSE` on the Mac before starting the build bridge. Run `bash scripts/setup-macos-signing.sh` once **on the Mac**.

For installers and archives, see [build targets](docs/development.md#build-and-update) and [Windows signing](docs/development.md#windows-authenticode-signing). The [container guide](docs/development.md#development-container) covers mirrors, caches and multiple checkouts.

</details>

## License

The [software](LICENSE) is available under MIT. The five built-in pets’ sprite sheets and animation frames use [CC BY-NC 4.0](docs/product/composer-pet-art-license.md) with additional permission to use them in the official Achbit app, including at work.

[Attributions](ATTRIBUTION.md) · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Citation](CITATION.cff)
