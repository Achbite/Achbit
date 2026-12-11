<p align="center">
  <img src="assets/brand/ac-mark.png" alt="Achbit AC logo" width="112">
</p>
<p align="center">
  <a href="https://github.com/Achbite/Achbit/releases">Download</a> ·
  <a href="docs/product/deepseek.md">DeepSeek setup</a> ·
  <a href="examples/README.md">Examples</a> ·
  <strong>English</strong> · <a href="README.zh-CN.md" lang="zh-CN">简体中文</a>
</p>

# Achbit

Achbit is a local-first coding agent with a desktop GUI, TUI, and CLI. Read and edit a project, run commands, work in a browser, and inspect the result in one conversation.

Connect your preferred model service, then extend the agent with Skills, CLI tools, MCP, and plugins. The **AC** mark recalls “Accepted” in programming contests.

[Overview](#see-it-in-action) · [Quick start](#quick-start) · [Collaboration](#collaboration-mode-experimental) · [Computer Use](#computer-use) · [Terminal](#terminal) · [Plugins](#plugins) · [Architecture](#how-it-fits-together) · [Build](#build-from-source) · [Documentation](#documentation)

## See it in action

![Achbit animated overview: a project conversation, browser interactions, GUI/TUI/CLI, and model and plugin extensions](assets/readme/achbit-overview-en.gif)

A 24-second workflow overview, combining an actual Achbit interface screenshot with illustrated browser interactions and terminal commands. [Watch / download MP4](assets/readme/achbit-overview-en.mp4) · [Animation source](assets/readme/achbit-overview.html)

## What you can do

| Work you want to do | How Achbit helps |
| --- | --- |
| **Understand and change a project** | Read files, edit code, run commands, and review results in one conversation. |
| **Check a running interface** | Use the built-in browser, Chrome DevTools MCP, or native macOS / Windows tools to observe and interact with applications. [Computer Use →](#computer-use) |
| **Work from the desktop or terminal** | GUI, TUI, and CLI share conversations and saved model connections. [Terminal →](#terminal) |
| **Choose a model service** | Connect supported APIs, local Ollama, or supported Coding Plans. Model profiles keep your endpoint and capability settings. [Models & services →](docs/product/model-services.md) |
| **Bring your own tools** | Add Skills, CLI tools, MCP servers, hosted services, and UI modules. Import or update plugin ZIPs from settings. [Plugins →](#plugins) |
| **Keep useful work with its result** | Inspect files, tool output, browser previews, and generated deliverables alongside the conversation. [Try a complete task →](examples/deepseek-browser-checklist/README.md) |

Start with a small task, then continue in the same conversation: **read the project → make a change → open the page → inspect the result**.

## Quick start

Download a package from [Releases](https://github.com/Achbite/Achbit/releases).

| Platform | Start Achbit |
| --- | --- |
| macOS Apple Silicon | Install the `.pkg`, then open `~/Applications/Achbit.app`, or open `Achbit.app` from the portable archive. |
| Windows x64 | Run the Setup installer, or open `Achbit.exe` from the portable ZIP. |
| Linux | Run the executable `.AppImage` for your architecture, or extract the tar archive and run `./Achbit`. |

1. Open **Settings → Models & services** and add an API connection or supported subscription. [DeepSeek setup →](docs/product/deepseek.md)
2. Choose a project folder and a model.
3. Give it a task: **“Read this project's README, explain its entry points, and cite the files you read.”**

![Achbit GUI with an English conversation and browser preview](assets/readme/achbit-computer-use-en.png)

The navigation holds your projects and conversations. Tool results stay with the conversation; files and browser previews open beside it.

Packages include their runtime. See [platform requirements and installation](docs/distribution.md) for WebView2, Linux desktop dependencies, and the packages available for each release.

Starting with 0.6.61, application data directories, environment variables and integration identifiers use Achbit names. A default first launch uses a new data directory; previous data and credentials are left untouched and are not automatically imported. See the [data directory guide](docs/distribution.md#product-identity-and-data-directories) when configuring launchers or integrations.

## Collaboration mode (experimental)

Use **Team** in the desktop app when a task calls for a coordinator and several contributors. Each main conversation has its own team and conversation bus.

1. Open a main conversation, select **Team** beside the Achbit logo, and the **Project collaboration** panel opens. If the panel is collapsed, choose **Open project collaboration**.
2. Under **Session members**, open **… → Organization and dependencies → Manage team → Add member**. Give the member a name and a deliverable, choose a runner, and save. A new conversation also offers **Add member** and **Apply template** directly.
3. Send your goal in the main conversation. For example, “Have the documentation reviewer check the installation steps and report any missing prerequisites.” To assign a specific task yourself, use **Assign task** in **Collaboration management**.
4. Open **Conversation bus** to follow handoffs. Select a member to inspect their tasks, tool calls, and results. Return to the main conversation for the coordinator’s summary.

Start with the built-in Achbit runner. To use Codex CLI, DeepSeek Harness, or Pi, first add and configure it under **Settings → Agent management → Add external Agent**.

![Switching to Team, adding a documentation reviewer, and opening the conversation bus in an example Achbit project](assets/readme/collaboration-en.gif)

[View the conversation bus as a still image](assets/readme/collaboration-bus-en.png)

## Computer Use

Move from code to its running interface. Achbit can open project pages in its built-in browser, inspect their contents, interact with controls, and capture the result. Chrome DevTools MCP and native macOS / Windows interaction provide additional ways to work with applications.

Try the **[Launch checklist](examples/launch-checklist/README.md)** project. It is a single HTML page with four tasks, filters, and saved progress. No installation or server is required.

> Open index.html in the built-in browser. Check two tasks, confirm 2 / 4 and 50%, filter the completed items, then reload and verify that the selections persist.

Open `examples/launch-checklist` as a project and use its [full prompt](examples/launch-checklist/prompt.en.txt). For a task that also creates a deliverable, see the [DeepSeek browser research example](examples/deepseek-browser-checklist/README.md).

See [Computer Use](plugins/computer-use/README.md) and [Chrome integration](plugins/chrome-devtools/README.md) for platform support and permissions.

## Terminal

After installing the macOS PKG, if your terminal cannot find `achbit`, run `~/.local/bin/achbit path install --shell zsh` and open a new terminal. Windows Setup already registers the user PATH. `achbit path status` distinguishes saved registration from the current terminal's PATH; `achbit path remove` undoes that registration.

```sh
achbit-cli connections
achbit-cli --model <profile-id> chat -C /path/to/project
achbit-tui -C /path/to/project
```

To start in minimal mode from your project directory, choose one:

```sh
achbit --minimal -C .                             # chat in the current terminal
achbit-tui --minimal -C .                         # full-screen chat
achbit --minimal ask "Explain this project" -C .  # one-shot question
```

`--minimal` applies `/simloop` before the new session's first task. It changes neither global settings nor permissions. In an existing session, use `/simloop` to switch or `/fullloop` to restore the session's creation recipe.

Copy the saved profile ID from `connections`. In TUI, use `/model` to choose a model and `/sessions` to continue a conversation. GUI, TUI, and CLI share connections and Session state. Portable launchers are listed in the [distribution guide](docs/distribution.md).

## Plugins

In **Settings → Plugins → Marketplace**, browse Skills, UI extensions, CLI tools or services. Select **Install & enable** to install a listed ZIP on the connected Host. Open the details to check its source, license and verification record, or download the package from its author. [Public plugin directory](https://github.com/Achbite/achbit-plugins)

Import an external plugin from **Settings → Plugins → All → Add…**, selecting its ZIP, directory or manifest. Achbit recognizes CLI tools (`achbit-tool.json`), hosted services (`achbit-service.json`), display modules (`achbit-ui.json`) and Skills (`SKILL.md`). MCP servers use the existing MCP settings. ZIP packages are extracted and validated by the Host before installation or update.

Plugins use shared discovery, invocation and cleanup protocols. A hosted service starts when enabled and releases its process/port when disabled; a compatible model endpoint is configured through the usual model connection settings. Task tools and context are assembled before model requests, keeping optional capabilities separate from the main Loop.

See the **[complete plugin development rules](docs/plugins/README.md)** for artifact layout, manifest fields, stdin/stdout contracts, lifecycle, file transport and validation. This describes generic extension contracts and does not add experimental plugins to the built-in catalog.

## How it fits together

| Part | Responsibility |
| --- | --- |
| [Session](userspace/session-core) | One agent loop for model turns, context, waiting, cancellation, and conversation history. |
| [Kernel](crates/achbit-kernel-runtime) | Tool execution, permissions, results, and resource lifetimes. |
| [GUI](userspace/gui), [TUI](shells/tui), [CLI](shells/cli) | Interfaces over the shared Session projection. |
| [Plugins](plugins) and Skills | Capabilities discovered and activated for the task. |

File operations can run together when their dependencies permit it. Long-running commands retain their running state, so later work waits for the result it needs. Computer Use follows the same tool and conversation lifecycle.

## Build from source

Install Docker and GNU Make. On Windows, use WSL2 with Docker integration. macOS native packaging also needs Xcode Command Line Tools, the repository's Rust toolchain, and Node.js.

On the host:

```sh
git clone https://github.com/Achbite/Achbit.git
cd Achbit
# macOS only, once before building:
bash scripts/setup-macos-signing.sh
make shell
```

`make shell` automatically checks and updates the development image before entering. Docker reuses unchanged layers and rebuilds affected layers when the Dockerfile, entrypoint or image build arguments change. No separate image-update command is needed.

To produce the standard Windows x64 ZIP and installer, prepare the [Windows signing profile](docs/development.md#windows-authenticode-signing) on the host before entering the container. Mac, Linux and Windows via WSL2 can reuse the same external profile.

Inside the container:

```sh
bash ./build.sh           # Runnable build for the development host
bash ./test.sh required  # Standard checks
```

Return to the host and open the program in `bin/macos-arm64`, `bin/win64`, or the matching Linux directory. Use `bash ./build.sh --stage package` when you need archives and installers. See [development and validation](docs/development.md) for individual targets and Debug builds.

## Documentation

- [Models, subscriptions, and usage](docs/product/model-services.md)
- [Conversations, settings, and extensions](docs/product/operations.md)
- [Plugin development and protocols](docs/plugins/README.md)
- [Workspace environments and permissions](docs/product/execution-environments.md)
- [Installation, updates, and local data](docs/distribution.md)
- [Examples](examples/README.md)
- [Contributing, issue and PR templates, and commit messages](CONTRIBUTING.md)

Project files and conversation records are stored locally. Prompts, selected context, and images are sent to your configured model service; connected tools may contact their own services.

## License

The software is available under MIT. The sprite sheets and animation frames of the five built-in pets are available under CC BY-NC 4.0, with an additional permission for use in the official application, including at work. [Software license](LICENSE) · [Pet artwork license](docs/product/composer-pet-art-license.md)

[Attributions](ATTRIBUTION.md) · [Third-party notices](THIRD_PARTY_NOTICES.md) · [Citation](CITATION.cff)
