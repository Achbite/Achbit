# Achbit installation and everyday use / Achbit 安装与日常使用

[English](#english) · [简体中文](#简体中文)

## English

On a new desktop installation, bundled plugins start enabled. Open **Settings → Plugins** to turn them off or back on. Each operation still follows its permissions. Search for **Frontend Design**, **Backend Design**, **Code Simplification** or **Skill Creator** to find the bundled guides.

Desktop packages include the GUI, CLI, TUI and Node.js. All three interfaces share model settings, conversation history and the background service. For a Linux server, see [Linux CLI and SSH Host](#linux-cli-and-ssh-host). You can run Achbit without installing a development toolchain.

### macOS

The application supports macOS 12 and later. Native desktop capture and interaction require macOS 15.2 or later. On macOS 12–15.1, Achbit reports the requirement before enabling desktop control; chat, file tools, and browser tools remain available.

Open `Achbit-<version>-macos-arm64.pkg` to install for the current user. When upgrading, save your work and quit the desktop app before continuing in Installer. The app is installed at `~/Applications/Achbit.app`; `achbit`, `achbit-cli`, and `achbit-tui` are installed in `~/.local/bin`. If `achbit` is already on your PATH, no registration is necessary. Otherwise, run `~/.local/bin/achbit path install --shell zsh` once and open a new terminal. The current user owns the application directory, so automatic updates do not require administrator privileges.

For the portable archive, use `./Achbit-CLI.command path install --shell zsh` from its extracted directory and keep the package there. See [terminal command registration](#terminal-command-registration) below for status and removal.

For the portable archive, open `Achbit.app`, `Achbit-CLI.command`, or `Achbit-TUI.command`. Keep their relative locations when moving the package. User files are stored separately, as listed below.

The macOS TUI uses the effective GUI selection under **Appearance → Advanced font settings → Terminal and code**. Double-clicking `Achbit-TUI.command` reuses an open Terminal window. Its dedicated tab closes after the shell exits successfully. When the `.command` launcher is run from an existing terminal, it restores that tab's original font and title on exit. The installed `achbit-tui` command opens a dedicated window and closes it on normal exit. Windows containing other tabs or processes are retained. Failed launches and nonzero exits leave the diagnostic window open. Other terminal windows and their defaults are unchanged.

Use `/font` to inspect the four bundled fonts and the system default, `/font compact` to change the current window, or `/font follow` to reload the GUI selection. Bundled terminal fonts preserve one cell for Latin characters and two for CJK characters. Custom terminal fonts must be monospaced. First launch may request permission to control Terminal; denial is reported. Launch diagnostics distinguish font preparation, window creation, font application, and the first TUI frame. `achbit-tui --in-place`, pipes, help, and `--smoke` use the current terminal without opening another window. See [Reading and appearance](product/operations.md#reading-and-appearance).

The macOS package contains `Achbit.app` and its separately signed helper, `Contents/Helpers/Achbit Computer Use.app`. Complete application updates replace the main app, helper, and runtime resources together. The helper performs desktop capture and interaction and needs Accessibility and Screen Recording permissions on first use. `computer.control status` reports the actual executing process. `bash build.sh --stage computer-use` updates the helper separately; before the next call, the Host shared by GUI, CLI, and TUI stops the old helper and starts the new one. Obtain new observations after replacement. Replacing the helper alone does not update Kernel tool definitions or the packaged runtime manual.

Use the same signing identity for macOS updates to retain the helper's permissions. First installation or a change from an ad-hoc signature may require authorization once. Routine updates should not reset permissions. Permission retention is separate from macOS reminders to continue allowing capture: the system may show another reminder for direct window capture without a signature failure. See [macOS signing](product/operations.md#macos-signing).

### Windows

Run `Achbit-<version>-win64-setup.exe`. The default application directory is `%LOCALAPPDATA%\Programs\Achbit`. Setup creates Start menu entries and adds the terminal command directory (`libexec\commands` under the installation) to the user PATH. Open a new terminal to use `achbit`, `achbit-cli`, and `achbit-tui`.

In an offline Windows workspace, plain `git` prefers Achbit's bundled local-command Git. You do not need to replace system Git or change your PATH. This lets Git read the current branch and repository root; writing a tag still needs approval for that one call. A normal terminal and explicitly approved Host commands keep using your own Git and its configuration. The package does not copy credentials into the sandbox or provide Git Bash or remote helpers there.

The GUI requires WebView2 Evergreen Runtime. Setup downloads and runs Microsoft's installer when WebView2 is missing and reports any installation failure. The portable archive uses the same user directories; launch `Achbit.exe`, `achbit-cli.bat`, or `achbit-tui.bat`. Uninstallation removes program files and the PATH entry added by this installation, while retaining user files.

`Achbit-Computer-Use.exe` performs desktop capture and interaction. The shared Host starts it on first use and reclaims it on shutdown. Closing one GUI window does not end work owned by other clients. Windows does not require separate Accessibility or Screen Recording permissions. An Achbit process running without administrator privileges cannot observe or control applications running as administrator. After the helper is replaced, the Host stops the old instance and starts the replacement before the next call; obtain new observations.

The Windows TUI opens a dedicated console and uses the GUI's terminal font and code size. `/font` selects one of four bundled fonts or the system monospace font; `/font follow` reloads the GUI choice, and `--font compact` selects a startup font. Normal exit closes the console; failure retains diagnostics and waits for Enter. `--in-place`, pipes, help, and `--smoke` preserve the current terminal and font. Bundled fonts load for the current login session. Custom fonts must be installed, monospaced, and supported by the Windows console; failures are reported.

### Linux

For automatic updates, download the `.AppImage` for your architecture, place it in a directory writable by your user, make it executable, and run it. Add `--cli` or `--tui` for terminal entrypoints. The tar.gz archive provides `Achbit`, `achbit-cli`, and `achbit-tui` and is updated by manual replacement. The desktop environment still needs GTK, WebKitGTK, and ALSA (`libasound2`, for completion sounds). AppImage contains the application update unit, not a complete set of system desktop libraries. See [Execution environments](product/execution-environments.md) for workspace shell requirements.

The standard Linux ARM64 desktop includes PDF Reader, arXiv, Documents and GitHub. No initial plugin download is needed. GitHub needs Bubblewrap and working user namespaces. Signing in and authorizing writes remain separate steps.

An application upgrade keeps separately installed versions, disabled settings and explicit removals. In **Settings → Plugins**, open the marketplace to update a plugin. **Restore preinstalled version** discards a separate installation and its rollback copy and returns to the application version without a download. **Roll back** switches to a previous separately installed version when available. See [plugin recovery](plugins/pdf-reader-pilot.md#install-and-maintain).

### Linux CLI and SSH Host

For a server without a desktop, use the minimal archive. It includes the CLI and Host. Supply Node.js separately. The minimal archive omits preinstalled native plugins and Skills. When the remote Host offers an official plugin for a task, approve installation in the conversation to continue. A local desktop installation only supplies plugins for its own Host. For the GUI or full-screen TUI, choose a [desktop package](#linux).

1. Run `uname -m` on the server. On [GitHub Releases](https://github.com/Achbite/Achbit/releases), choose `Achbit-CLI-<version>-linux-x64-minimal.tar.xz` for `x86_64` or `Achbit-CLI-<version>-linux-arm64-minimal.tar.xz` for `aarch64`. Download the matching `.tar.xz.sha256` file alongside it.
2. In the download directory, run `sha256sum -c` followed by the name of the `.sha256` file. Once it reports `OK`, extract the entire archive and keep its contents together.
3. As the SSH user, run `./achbit-cli --check-env` in the extracted directory. You need glibc 2.28+ with libm and ldd, `libgcc_s.so.1`, `libdbus-1.so.3`, `/bin/sh`, coreutils and Node.js 20+ with JSON import attributes (20.10+ on the 20.x line, 22 recommended). If a non-interactive SSH shell cannot find Node.js, set `ACHBIT_NODE` to its absolute path in that environment. Workspace sandbox commands also need Bubblewrap and user namespaces.
4. Allow local TCP forwarding to the server's loopback interface. From the computer with the desktop package, substitute your SSH host and remote launcher path in these commands.

```sh
ssh devbox /opt/achbit/achbit-cli --check-env
achbit-cli ssh connect --host devbox --remote-cli /opt/achbit/achbit-cli --wait
```

If Secret Service is unavailable, choose how the SSH Host stores new credentials. On a trusted server run `./achbit-cli auth storage file` to remember them. The encryption key and encrypted files both live under your server account. For memory only, connect the GUI first or run `./achbit-cli start-host`, then use `./achbit-cli auth storage ephemeral`. A Host restart clears memory credentials. You can now add an API key in the connected GUI or run `./achbit-cli auth login openai-codex device` and enter the one-time code in your local browser. See [SSH sign-in](product/model-services.md#sign-in-over-ssh-on-linux).

[Optional PATH registration](#terminal-command-registration) adds `achbit` and `achbit-cli` for this package. Before switching, use the new CLI as the SSH user to run `./achbit-cli plugins preflight --previous-dir /path/to/old-package`. Keep the old package if you rely on an offline plugin that has no separate installation. Finish tasks, close connected clients, stop any persistent Host with `./achbit-cli stop-host`, then replace the complete program directory. Keep user data separate.

### Start or resume a conversation

1. Open **Settings → Models & services** and add an API connection or supported subscription.
2. Choose a project folder and a model. Try asking “Read this project's README, explain its entry points, and cite the files you read.”
3. Read the answer and tool results in the conversation. Open a referenced file or browser preview beside it. Use the navigation to return to the project and continue the conversation.

Once the terminal commands below are available, run `achbit-cli connections` to list saved profiles. Start a CLI conversation with `achbit-cli --model <profile-id> chat -C .` from the project folder, using the ID from that list. In the TUI, use `/model` to choose a profile and `/sessions` to resume a conversation.

Select **View changes** below a reply to [review edits](product/conversation-reading.md#reviewing-file-changes). Set **Diff layout** and **Open files with** in **Settings → Files & preview**.

On macOS or Windows with a local Host, enable a built-in [desktop pet](product/ui-plugins.md#composer-pets) in **Settings → Appearance**. Hover over the pet and select the pencil to start a separate chat with the default model. The middle button lists active chats. Select the bell to pin the first chat's title and status. Moving away hides just the toolbar. Select the card to open the chat, or hover over the pet and select the chevron to hide the card.

### Collaborate in a conversation (experimental)

1. Select **Team** in the sidebar. The main chat stays open. Select **Open project collaboration** on the **Project collaboration** card.
2. Open **…** beside **Session members**. Under **Organization and dependencies**, expand **Manage team**, choose **Add member**, enter a name and a deliverable, choose a runner, and save. In a new conversation, you can also use **Apply template**.
3. Send the goal in the main conversation. Open **Conversation bus** to follow handoffs, or select a member to inspect their tasks, tool calls, and results.

Achbit is available as a built-in runner. For Codex CLI, DeepSeek Harness, or Pi, first configure it under **Settings → Agent management → Add external Agent**. To let the coordinator assemble the team, enable full member configuration for this conversation in **Collaboration settings**.

### Terminal command registration

- **macOS and Linux:** Registration is opt-in and applies to the selected shell. On Linux, start with `./achbit-cli path install --shell bash` from the archive or `./Achbit.AppImage --cli path install --shell bash` (substitute the actual AppImage filename). `achbit path status --shell bash` distinguishes the entry saved in that shell's profile from the PATH inherited by this process. `achbit path remove --shell bash` removes only Achbit's marked entry; open a new terminal after install or remove. Use `zsh` or `fish` for those shells instead. Wrappers in `~/.local/share/achbit/commands` may serve multiple shells and are retained on removal. Unrelated launchers and symlinked profiles are not overwritten.
- **Windows:** Setup normally registers the commands already. With a portable package, run `.\achbit-cli.bat path install` in its extracted directory. `achbit path status` distinguishes the saved user PATH from the current process PATH. `achbit path remove` undoes an entry owned by that installation, not an unrelated manual registration. Reopen the terminal to pick up changes.

Once the commands are available, try `achbit --minimal -C .` (chat) or `achbit --minimal ask "Explain this project" -C .` (one answer). Desktop packages also provide `achbit-tui --minimal -C .` (full-screen). No system-wide PATH change is required.

### User directories

| Purpose | macOS | Windows | Linux |
| --- | --- | --- | --- |
| Configuration | `~/Library/Application Support/Achbit/config` | `%APPDATA%\Achbit\config` | `${XDG_CONFIG_HOME:-~/.config}/Achbit` |
| Persistent data | `~/Library/Application Support/Achbit/data` | `%LOCALAPPDATA%\Achbit\Data` | `${XDG_DATA_HOME:-~/.local/share}/Achbit` |
| Cache | `~/Library/Caches/Achbit` | `%LOCALAPPDATA%\Achbit\Cache` | `${XDG_CACHE_HOME:-~/.cache}/Achbit` |
| Temporary files | `Achbit` under the system user temporary directory | `%TEMP%\Achbit` | `Achbit` under the system temporary directory |
| Logs | `~/Library/Logs/Achbit` | `%LOCALAPPDATA%\Achbit\Logs` | `${XDG_STATE_HOME:-~/.local/state}/Achbit/log` |

Within the configuration directory, `user/local/settings` stores settings and model profiles. `user/local/secrets` holds the model credential index. On macOS, restoring the encrypted credentials also requires the matching key from the data directory. Windows uses the system credential store. Linux defaults to the system keyring. Linux file storage also requires the matching `model-credentials.key` in the data directory. Memory-only credentials expire when the Host stops. Before changing storage, upgrade the CLI and Host together and back up both directories. Older Linux versions cannot read an index containing file or memory-only entries. See [model credentials](product/model-services.md#external-cli-accounts). The persistent data directory's `agent-runtime` contains conversation databases, attachments, tool records, and session work directories. Referenced previews, screenshots, and generated files remain with the session and are not disposable cache. On macOS and Windows, Chrome file tools use the session's private work directory as their root and process working directory. Relative screenshot paths resolve there. Project and attachment directories are not automatically added as roots. The upstream system temporary directory remains available.

Cache contains regenerable content. macOS WebKit website storage uses the system Library location. Each shell call has its own temporary directory, removed when the call and its children finish. Save files needed later to the session work directory or an authorized project directory. GUI startup diagnostics are under `host-startup` in the log directory; a CLI-started background service writes `achbit-kernel.log`.

Set `ACHBIT_USER_ROOT` to use an isolated user root. Achbit then places configuration, persistent data, cache, temporary files, and logs in its `config`, `data`, `cache`, `tmp`, and `logs` subdirectories. Clients intended to share state must use the same value. Without it, the platform defaults above apply. Applications and launchers locate program resources automatically; no global internal resource variables are needed.

### Configuration preparation and backups

Installation or first launch creates the required user directories. macOS uses the actual launching user's directories; Windows Setup uses those of the installing user.

When configuration conflicts are found, Achbit saves the original files and validation errors under `config-backups/<record>` in persistent data, then removes obsolete permission fields and fills missing permission defaults. Invalid model configuration is restored to the built-in template, after which model services must be configured again. Valid permissions and other settings, local secret files, and conversation data are preserved.

Valid files are not rewritten, and repeated launches do not repeat backups. Malformed JSON, read failures, and invalid default model selections retain their original errors. Backup or write failures are reported. Installation configuration preparation cannot run concurrently against an in-use application data directory.

### Updates and configuration changes

Local GUI builds from 0.6.63 support complete application updates. **Settings → General → Automatic updates** is enabled by default: the GUI checks after startup and every 30 minutes. Disabling it stops automatic checks and installation; a download already in progress may finish. Manual checks remain available under **Settings → About**. SSH and connect-only windows do not install updates; close them before updating the local installation.

A sidebar exclamation mark means the last update operation failed, not that a new version is available. If a check times out or the TLS connection closes during the handshake, Achbit retries the release feed up to twice before showing the warning. Hover over the warning or open **Settings → About** to see the error; click the warning to check again.

Updates are downloaded from GitHub Releases and verified against their update signature. Automatic installation waits for all tasks, approvals, and background work to finish, other clients using the same installation to close, settings to be saved, and 15 seconds without input in the Achbit window. Activity in other applications does not reset this timer. Once an update is ready, click the sidebar update arrow or **Install update and restart** in About to attempt installation immediately. This skips the input grace period. If tasks, approvals, unsaved settings or IME composition remain, a confirmation explains what will stop or be discarded. Canceling leaves tasks running. Confirming permits the Host to cancel tasks and clean up their resources; unfinished tasks do not resume automatically after the update. Manual updates can stop a persistent Host. In-flight requests still finish before preparation, and other clients using the same installation must release it before replacement. While confirmation is open, the update entrypoints show that they are waiting for your decision. The update arrow's tooltip shows the actual reason for waiting. Achbit restores workbench drafts and the current view after restart. On macOS and Windows, an unsent desktop pet draft or a message awaiting confirmation postpones automatic installation, even when collapsed. Manual installation warns before clearing the editor. Save unsent text separately before confirming. The updater does not launch the GUI while it is closed.

Clients at 0.6.62 or earlier need one manual installation of a version containing the updater. New macOS packages install under `~/Applications`. Previous `/Applications` copies and old launchers are not removed automatically. Start the new copy and put `~/.local/bin` first in your terminal PATH. Both locations use the same user data; do not open both copies together.

A persistent Host started with `achbit-cli start-host` blocks automatic installation until stopped with `achbit-cli stop-host`. Finish tasks and close all clients before running an installer or replacing a portable package manually. Settings, sessions, and attachments are in separate user directories and are not included in or overwritten by the program package. Download, signature, and installation failures are reported and can be retried.

If Windows Setup cannot replace program files, it retains the previous application or its recovery files and writes the original error to `%LOCALAPPDATA%\Achbit\Logs\installer-error.log`. The error dialog shows this path.

Reopen Achbit after a complete program update. For individual changes, see [when a setting, plugin, guide or executable takes effect](product/operations.md#updates); not every change needs a restart.

PDF reading uses the bundled web reader and local Rust PDF plugin. The Documents plugin exports PDFs through the bundled Rust Typst renderer with self-contained Typst input. HTML and Markdown exports preserve their formats. Users do not need to install or configure Python.

### Product identity and data directories

The product is Achbit, with the AC icon and main entrypoint `Achbit.app`, `Achbit.exe`, or `Achbit`. Commands are `achbit`, `achbit-cli`, and `achbit-tui`. macOS portable packages include `Achbit-CLI.command` and `Achbit-TUI.command`; Debug control uses `achbit-debug`. The Computer Use helper is `Achbit Computer Use.app` or `Achbit-Computer-Use.exe`.

From 0.6.61, user directories, Debug data directories, environment variables, communication protocols, application identifiers, and the default local signing name use Achbit. A default first launch uses the directories listed above and does not discover, import, or migrate earlier product data. Existing data and credentials are not deleted. Custom launch scripts, remote Hosts, and external integrations should use the current `ACHBIT_*` variables and `achbit.*` interfaces. On macOS, `ACHBIT_MACOS_SIGN_IDENTITY` can select an existing certificate fingerprint. Consult repository Releases for available downloads and publication status.

## 简体中文

首次安装桌面版时，随包插件默认启用。在**设置 → 插件**中可以按需停用或重新启用。执行操作时仍需满足相应权限。搜索**前端设计**、**后端设计**、**代码简化**或**技能创建**即可找到随包指引。

桌面包包含图形界面（GUI）、命令行（CLI）、终端界面（TUI）和 Node.js。三个界面共享模型设置、会话历史和后台服务。Linux 服务器可选用 [Linux CLI 与 SSH Host](#linux-cli-与-ssh-host)。使用时无需安装开发工具链。

### 在 macOS 上安装

Achbit 支持 macOS 12 及以上版本。原生桌面截屏与交互需要 macOS 15.2 及以上版本。在 macOS 12 至 15.1 上，启用桌面控制时会提示系统版本要求，聊天、文件工具和浏览器工具仍可使用。

Apple Silicon 用户可以打开 `Achbit-<version>-macos-arm64.pkg`，为当前用户安装。升级时，请先保存工作并退出桌面应用，再继续安装。程序位于 `~/Applications/Achbit.app`，`achbit`、`achbit-cli` 和 `achbit-tui` 位于 `~/.local/bin`。如果终端已经能找到 `achbit`，即可直接使用。否则运行一次 `~/.local/bin/achbit path install --shell zsh`，再打开一个新终端。当前用户拥有应用目录，自动更新无需管理员权限。

使用便携包时，解压后打开 `Achbit.app`、`Achbit-CLI.command` 或 `Achbit-TUI.command`。需要注册命令时，在解压目录运行 `./Achbit-CLI.command path install --shell zsh`，然后保留该目录。移动整包时保持启动器与应用的相对位置。用户文件单独保存。查询或移除命令见[注册终端命令](#注册终端命令)。

macOS 的 TUI 跟随 GUI **外观 → 高级字体设置 → 终端与代码** 的有效选择。双击 `Achbit-TUI.command` 会复用已打开的 Terminal 窗口，Shell 正常退出后关闭专用标签页。从现有终端运行该启动器，退出时会恢复原标签页的字体和标题。安装后的 `achbit-tui` 会打开专用窗口，正常退出时关闭。带有其他标签页或进程的窗口会保留。启动失败或退出码非零时会保留诊断窗口。其他终端的字体和默认设置不受影响。

用 `/font` 查看四款随包字体和系统默认字体，`/font compact` 调整当前窗口，`/font follow` 重新应用 GUI 的选择。随包字体为拉丁字符保留一格，为中日韩字符保留两格。自定义字体须为等宽字体。首次启动可能请求控制 Terminal 的权限，拒绝后会显示相应错误。启动诊断分别记录字体准备、窗口创建、应用字体和 TUI 首帧。`achbit-tui --in-place`、管道输入、帮助和 `--smoke` 都在当前终端运行。详见[阅读与外观（英文）](product/operations.md#reading-and-appearance)。

macOS 包含 `Achbit.app` 以及单独签名的辅助程序 `Contents/Helpers/Achbit Computer Use.app`。完整更新会一并替换主应用、辅助程序和运行资源。辅助程序负责截屏与桌面交互，首次使用时需要授权“辅助功能”和“屏幕录制”。`computer.control status` 显示实际执行进程。单独运行 `bash build.sh --stage computer-use` 更新辅助程序后，GUI、CLI 与 TUI 共用的 Host 会在下次调用前停止旧进程并启动新进程。此时应重新获取桌面观察结果。只替换辅助程序时，Kernel 工具定义和随包运行手册仍使用原版本。

macOS 更新使用相同签名身份可保留辅助程序权限。首次安装或从临时签名切换时，可能需要授权一次。常规更新应保留已有权限。即使签名有效，macOS 也可能再次询问是否继续允许直接捕获窗口。详见 [macOS 签名说明（英文）](product/operations.md#macos-signing)。

### 在 Windows 上安装

运行 `Achbit-<version>-win64-setup.exe`。默认安装目录为 `%LOCALAPPDATA%\Programs\Achbit`。安装程序会创建开始菜单入口，并把安装目录下的 `libexec\commands` 添加到用户 PATH。打开一个新终端即可使用 `achbit`、`achbit-cli` 和 `achbit-tui`。

Windows 离线工作区的 `git` 优先使用 Achbit 随包提供的本地命令版，无需替换系统 Git 或修改 PATH。读取当前分支和仓库根目录无需写权限；写标签仍需为该次调用单独批准。普通终端和明确批准的 Host 命令继续使用原有 Git 和配置。包体不会把凭据复制到沙箱，也不在其中提供 Git Bash 或远端传输助手。

GUI 需要 WebView2 Evergreen Runtime。缺少时，安装程序会下载并运行微软的安装器，失败时显示原因。便携 ZIP 使用相同的用户目录，解压后可运行 `Achbit.exe`、`achbit-cli.bat` 或 `achbit-tui.bat`。卸载会移除程序文件及本次安装添加的 PATH 项，并保留用户文件。

`Achbit-Computer-Use.exe` 负责截屏与桌面交互。共享 Host 在首次调用时启动它，在关闭时回收它。关闭一个 GUI 窗口时，其他客户端的任务会继续。Windows 无需单独授予辅助功能或屏幕录制权限。以普通用户运行的 Achbit 无法观察或控制以管理员身份运行的应用。替换辅助程序后，Host 会在下次调用前停止旧进程并启动新进程，此时应重新获取桌面观察结果。

Windows 的 TUI 会打开专用控制台，使用 GUI 中选择的终端字体和代码字号。`/font` 可选择四款随包字体之一或系统等宽字体，`/font follow` 重新跟随 GUI 设置，启动时可用 `--font compact` 选择字体。正常退出时会关闭控制台，失败时会保留诊断信息并等待按回车。`--in-place`、管道输入、帮助和 `--smoke` 均沿用当前终端与字体。随包字体只为本次登录会话加载。自定义字体须已安装、等宽且受 Windows 控制台支持，无法应用时会显示错误。

### 在 Linux 上安装

需要自动更新时，下载与 CPU 架构匹配的 `.AppImage`，放在当前用户可写的目录，赋予执行权限后运行。加 `--cli` 或 `--tui` 可启动相应的终端界面。`tar.gz` 便携包提供 `Achbit`、`achbit-cli` 和 `achbit-tui`，可通过手动替换整包更新。桌面环境需要提供 GTK、WebKitGTK 和用于完成提示音的 ALSA（`libasound2`）。工作区 Shell 的要求见[执行环境（英文）](product/execution-environments.md)。

Linux ARM64 标准桌面版预装 PDF 阅读、arXiv、Documents 和 GitHub，首次使用无需下载插件。GitHub 需要 Bubblewrap 和可用的用户命名空间。账号登录和写入授权仍需单独确认。

升级应用会保留单独安装的版本，已停用或明确移除的插件也会保持原状。在**设置 → 插件**中打开插件市场可更新插件。**恢复预装版**会移除单独安装的版本和回退副本，直接使用应用随附的版本，无需下载。已有上一个单独安装的版本时，可选**回退**切换到该版本。详见[插件恢复说明（英文）](plugins/pdf-reader-pilot.md#install-and-maintain)。

### Linux CLI 与 SSH Host

没有桌面环境的服务器可使用精简包，内含 CLI 和 Host，需另备 Node.js。精简包不预装原生插件和 Skill。本机桌面版的预装插件只供本机 Host 使用。远端 Host 找到合适的官方插件并发起安装申请时，可在对话中批准后继续任务。需要图形界面或全屏 TUI 时，请选择[桌面包](#在-linux-上安装)。

1. 在服务器执行 `uname -m`。到 [GitHub Releases](https://github.com/Achbite/Achbit/releases) 下载对应架构的精简包。`x86_64` 选 `Achbit-CLI-<version>-linux-x64-minimal.tar.xz`，`aarch64` 选 `Achbit-CLI-<version>-linux-arm64-minimal.tar.xz`。把同名的 `.tar.xz.sha256` 校验文件下载到同一目录。
2. 在下载目录中执行 `sha256sum -c`，命令后接 `.sha256` 文件名。校验通过后解压整包，保留目录结构。
3. 用 SSH 登录账号进入解压目录，运行 `./achbit-cli --check-env`。系统需提供 glibc 2.28+（含 libm 和 ldd）、`libgcc_s.so.1`、`libdbus-1.so.3`、`/bin/sh`、coreutils 和支持 JSON 导入属性的 Node.js 20+（20.x 最低 20.10，推荐 22）。若 SSH 非交互式 Shell 找不到 Node.js，请在该环境中将 `ACHBIT_NODE` 设为其绝对路径。工作区沙箱命令还需要 Bubblewrap 和用户命名空间。
4. 允许 SSH 本地 TCP 端口转发至服务器回环地址。在安装了桌面包的电脑上执行以下命令，把 `devbox` 和远端启动器路径换成实际值。

```sh
ssh devbox /opt/achbit/achbit-cli --check-env
achbit-cli ssh connect --host devbox --remote-cli /opt/achbit/achbit-cli --wait
```

服务器没有可用的 Secret Service 时，先在远端选择新凭据的保存方式。可信服务器可用 `./achbit-cli auth storage file` 记住登录，密文和密钥分别保存在服务器当前账户下。如需仅在内存中保留凭据，先连接 GUI 或执行 `./achbit-cli start-host`，再用 `./achbit-cli auth storage ephemeral`，Host 重启后需重新登录。接着可在已连接的 GUI 添加 API Key，或执行 `./achbit-cli auth login openai-codex device`，在本地浏览器输入一次性设备码。详见 [SSH 登录说明](product/model-services.md#sign-in-over-ssh-on-linux)。

精简包可按需[注册终端命令](#注册终端命令)，提供 `achbit` 和 `achbit-cli` 两个入口。切换前用 SSH 账号运行新版 `./achbit-cli plugins preflight --previous-dir /旧安装目录`。若离线使用的插件还没有单独安装，请保留原安装包。先结束任务并关闭已连接的客户端，如有常驻 Host，用 `./achbit-cli stop-host` 停止，再整体替换程序目录。用户数据单独保存。

### 开始或继续会话

1. 打开 **设置 → 模型与服务**，添加 API 连接或受支持的订阅。
2. 选择项目文件夹和模型。可以试着问：“读一下这个项目的 README，说明它的入口，并列出你读过的文件。”
3. 在会话中查看回答和工具结果。点击引用的文件或浏览器预览可在旁边查看。之后可以从导航栏回到项目并继续这段会话。

注册好下文的终端命令后，运行 `achbit-cli connections` 查看已保存的模型配置。从项目目录执行 `achbit-cli --model <profile-id> chat -C .` 即可开始 CLI 会话，请将 `<profile-id>` 换成列表中的配置 ID。在 TUI 中，`/model` 用于选择模型，`/sessions` 用于继续已有会话。

点回答下方的 **查看变更**，逐个[核对文件修改](product/conversation-reading.md#reviewing-file-changes)。在 **设置 → 文件与预览** 调整 **差异布局** 和 **文件默认打开方式**。

在 macOS 或 Windows 上连接本地 Host 时，可在 **设置 → 外观** 启用内置[桌宠](product/ui-plugins.md#composer-pets)。鼠标移到桌宠上，点铅笔即可用默认模型另开一段对话。中间的按钮列出活动会话。点铃铛后，第一条会话的标题和状态会常驻，移开鼠标只隐藏操作栏。点击卡片可打开该会话，再次移入桌宠并点下箭头可收起卡片。

### 在对话中使用协作（实验性）

1. 在左侧栏选择 **协作**，主对话会保持打开。在「项目协作」卡片上点 **查看项目协作**。
2. 点 **会话成员** 旁的 **…**，在「组织与依赖」下展开 **管理成员**，点 **添加成员**。填写名称和预期交付物，选择执行器并保存。新对话也可以直接 **采用模板**。
3. 在主对话发送目标。打开 **会话总线** 看任务交接，点成员名字看任务、工具调用和结果。

可直接使用内置 Achbit。要使用 Codex CLI、DeepSeek Harness 或 Pi，先到 **设置 → Agent 管理 → 添加外部 Agent** 配置执行器。若想让中心 Agent 自行组队，可在当前对话的 **协作设置** 中开启完全配置成员。

### 注册终端命令

- **macOS 与 Linux**　按所用 Shell 自行注册。在 Linux 便携包目录中执行 `./achbit-cli path install --shell bash`，或执行 `./Achbit.AppImage --cli path install --shell bash`，并将 AppImage 文件名换成实际名称。`achbit path status --shell bash` 分别显示 Shell 配置中保存的入口和当前进程收到的 PATH。`achbit path remove --shell bash` 只移除带 Achbit 标记的条目。安装或移除后请重新打开终端。使用 Zsh 或 Fish 时将 `bash` 换成 `zsh` 或 `fish`。多个 Shell 可以共用 `~/.local/share/achbit/commands` 下的启动脚本，移除注册后这些脚本仍保留。无关启动器和符号链接指向的 Shell 配置不会被覆盖。
- **Windows**　安装版通常已注册命令。便携包可在解压目录运行 `.\achbit-cli.bat path install`。`achbit path status` 分别显示已保存的用户 PATH 和当前进程 PATH。`achbit path remove` 移除由本次安装管理的条目，手工添加的其他路径会保留。重新打开终端即可应用更改。

命令可用后，在项目目录试用 `achbit --minimal -C .`（对话）或 `achbit --minimal ask "解释这个项目" -C .`（一次回答）。桌面包还提供 `achbit-tui --minimal -C .`（全屏）。无需修改系统级 PATH。

### 用户目录

| 用途 | macOS | Windows | Linux |
| --- | --- | --- | --- |
| 配置 | `~/Library/Application Support/Achbit/config` | `%APPDATA%\Achbit\config` | `${XDG_CONFIG_HOME:-~/.config}/Achbit` |
| 持久数据 | `~/Library/Application Support/Achbit/data` | `%LOCALAPPDATA%\Achbit\Data` | `${XDG_DATA_HOME:-~/.local/share}/Achbit` |
| 缓存 | `~/Library/Caches/Achbit` | `%LOCALAPPDATA%\Achbit\Cache` | `${XDG_CACHE_HOME:-~/.cache}/Achbit` |
| 临时文件 | 系统用户临时目录下的 `Achbit` | `%TEMP%\Achbit` | 系统临时目录下的 `Achbit` |
| 日志 | `~/Library/Logs/Achbit` | `%LOCALAPPDATA%\Achbit\Logs` | `${XDG_STATE_HOME:-~/.local/state}/Achbit/log` |

配置目录中的 `user/local/settings` 保存设置和模型配置，`user/local/secrets` 保存模型凭据索引。macOS 恢复加密凭据还需要数据目录中配套的密钥。Windows 使用系统凭据存储，Linux 默认使用系统密钥环。Linux 文件模式还需要数据目录中配套的 `model-credentials.key`，内存模式的凭据在 Host 停止后失效。切换前请同时升级 CLI 和 Host，并备份配置目录与数据目录。旧版 Linux 无法读取含文件模式或内存模式记录的索引。详见[模型凭据说明（英文）](product/model-services.md#external-cli-accounts)。持久数据目录中的 `agent-runtime` 保存会话数据库、附件、工具记录和会话工作目录。被引用的预览、截屏和生成文件随会话保留，清理缓存时应保留它们。在 macOS 和 Windows 上，Chrome 文件工具以会话的私有工作目录作为根目录和进程工作目录，相对截屏路径也从该处解析。项目和附件目录不会自动加入根目录，上游系统临时目录仍可用。

缓存存放可以重新生成的内容。macOS WebKit 的网站存储使用系统 Library 目录。每次 Shell 调用有单独的临时目录，调用及其子进程结束后会移除。需要保留的文件请保存到会话工作目录或已授权的项目目录。GUI 启动诊断保存在日志目录的 `host-startup` 子目录。由 CLI 启动的后台服务写入 `achbit-kernel.log`。

设置 `ACHBIT_USER_ROOT` 可切换到独立用户根目录，其下的 `config`、`data`、`cache`、`tmp` 和 `logs` 分别保存配置、持久数据、缓存、临时文件和日志。需要共享状态的客户端须使用相同的值。未设置时使用上表的系统默认路径。应用和启动器会自动查找程序资源，无需设置全局内部资源变量。

### 配置准备与备份

安装或首次启动时会创建所需用户目录。macOS 使用实际启动应用的用户目录，Windows 安装器使用执行安装的用户目录。

遇到配置冲突时，Achbit 会将原始文件和校验错误保存在持久数据目录的 `config-backups/<record>` 下，然后移除过时的权限字段并补齐缺失的默认权限。无效的模型配置会恢复到内置模板，之后需要重新配置模型服务。有效权限和其他设置、本地凭据文件及会话数据均会保留。

有效配置保持原样，重复启动也不会重复备份。JSON 格式错误、读取失败和无效的默认模型选择都会保留原始错误。备份或写入失败时会显示原因。准备安装配置前，请先关闭正在使用同一数据目录的应用。

### 更新与配置变更

从 0.6.63 起，本地 GUI 支持完整应用更新。**设置 → 通用 → 自动更新** 默认开启，GUI 在启动后检查一次，之后每 30 分钟检查一次。关闭该选项会停止自动检查和安装，已开始的下载仍可能完成。可以从 **设置 → 关于** 手动检查。SSH 和仅连接模式窗口无法安装更新，更新本地安装前请先关闭这些窗口。

侧栏出现感叹号表示上次更新操作失败。检查超时或 TLS 握手时连接中断时，Achbit 最多再试两次，然后显示警告。将指针移到警告上或打开 **设置 → 关于** 可查看原始错误，点击警告可重新检查。

更新从 GitHub Releases 下载并校验更新签名。自动安装会等待任务、审批和后台工作结束，使用同一安装目录的其他客户端关闭，设置保存完毕，且 Achbit 窗口连续 15 秒没有输入。在其他应用中操作不会重置计时。更新就绪后，可点击侧栏更新箭头或 **关于 → 安装更新并重启**，跳过这 15 秒等待。如果仍有任务、审批、未保存的设置或输入法正在组字，确认框会说明哪些工作将停止、哪些内容会丢失。取消后任务继续运行。确认后 Host 可以取消任务并回收资源，未完成的任务在更新后不会自动恢复。手动更新可以停止常驻 Host，但会先等在途请求结束，并等其他客户端释放同一安装。确认框打开期间，各个更新入口都会显示正在等待决定，箭头提示会显示具体等待原因。重启后会恢复工作台草稿和先前视图。在 macOS 和 Windows 上，桌宠有草稿或消息等待发送确认时，自动安装会暂缓，收起浮窗后也会保留。手动安装会提示浮窗内容将被清除，请在确认前另存草稿。GUI 已关闭时，更新器不会自行启动它。

0.6.62 及更早版本需要先手动安装一次带更新器的新版本。新的 macOS 安装包安装在 `~/Applications`，此前位于 `/Applications` 的旧副本和旧启动器会保留。请启动新副本，并将 `~/.local/bin` 放在终端 PATH 前面。两个安装位置共用用户数据，请每次只打开其中一个。

通过 `achbit-cli start-host` 启动的常驻 Host 会阻止自动安装，执行 `achbit-cli stop-host` 后才能继续。手动运行安装器或替换便携包前，先完成任务并关闭所有客户端。设置、会话和附件保存在独立的用户目录，替换程序包会保留这些内容。下载、签名校验或安装失败时会显示错误，可以重试。

Windows 安装器无法替换程序文件时，会保留原应用或可恢复的文件，并将原始错误写入 `%LOCALAPPDATA%\Achbit\Logs\installer-error.log`。错误对话框中会显示该路径。

完整更新后请重新打开 Achbit。单项设置、插件、手册或可执行文件的生效时机见[变更何时生效（英文）](product/operations.md#updates)。

PDF 阅读使用随包的网页阅读器和本地 Rust PDF 插件。Documents 插件使用随包的 Rust Typst 渲染器，通过自包含的 Typst 输入导出 PDF。HTML 和 Markdown 导出会保留各自的格式。用户无需安装或配置 Python。

### 产品标识与数据目录

产品名为 Achbit，图标为 AC。各平台图形入口分别是 `Achbit.app`、`Achbit.exe` 和 `Achbit`，终端命令为 `achbit`、`achbit-cli` 和 `achbit-tui`。macOS 便携包另附 `Achbit-CLI.command` 和 `Achbit-TUI.command`。Debug 控制入口为 `achbit-debug`。桌面交互辅助程序为 `Achbit Computer Use.app` 或 `Achbit-Computer-Use.exe`。

从 0.6.61 起，用户目录、Debug 数据目录、环境变量、通信协议、应用标识和默认本地签名名称均使用 Achbit。默认首次启动使用上表中的目录，此前产品的数据和凭据保留原处，需要自行处理旧数据的迁移。自定义启动脚本、远端 Host 和外部集成应使用当前的 `ACHBIT_*` 变量和 `achbit.*` 接口。在 macOS 上可用 `ACHBIT_MACOS_SIGN_IDENTITY` 指定现有证书指纹。可用下载和发布状态见仓库的 Releases 页面。
