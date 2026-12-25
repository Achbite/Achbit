<h1 align="center"><img src="assets/readme/achbit-loop.jpg" alt="Achbit · Agent Loop、插件与协作" width="100%"></h1>

<p align="center">
  <a href="https://github.com/Achbite/Achbit/releases"><strong>下载</strong></a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="assets/readme/walkthrough-zh.mp4">41 秒演示</a> ·
  <a href="README.md" lang="en">English</a>
</p>

**Achbit 是一个本地优先的编程 Agent。** 在终端里读代码、改文件、跑命令，回到桌面继续同一段对话，打开预览检查结果。你可以自己选模型、按任务调用插件，也可以让其他 Agent 独立复核。

## 从一张发布清单开始

[发布清单](examples/launch-checklist/README.md)里有四项任务。勾选两项，切到「已完成」，进度该保持 **50%**，还是变成 **100%**？

[![在回复的交互预览中勾选 Build 和 Verify，再切到已完成。只显示两项，进度仍为 2 / 4 和 50%。](assets/readme/loop-zh.gif)](assets/readme/loop-zh.gif)

[01 验证进度](#agent-loop) → [02 生成清单](#插件) → [03 派单复核](#协作)

录制使用本地预设模型回复。Achbit 在隔离的示例项目中实际读取源码、写入文件、派发任务。录制时已允许项目写入和委派。

## 快速开始

1. [下载桌面版](https://github.com/Achbite/Achbit/releases)，在 **设置 → 模型与服务** 连接 API、本地 Ollama 或支持的订阅。[配置 DeepSeek](docs/product/deepseek.md) · [选择模型](docs/product/model-services.md)
2. 选择项目目录和模型。要试用上面的例子，打开本仓库的 `examples/launch-checklist`，无需另起服务。
3. 先让 Agent 读代码，再决定下一步。

> 读一下 `index.html`。切换到 Completed 时，进度条的分母是什么？引用对应的代码，给我三个验收步骤，先不要改文件。

<details>
<summary>安装与更新 · macOS、Windows、Linux</summary>

- **macOS Apple Silicon**　安装 `.pkg` 后打开 `~/Applications/Achbit.app`，或直接打开解压后的 `Achbit.app`。
- **Windows x64**　运行 Setup，或从便携 ZIP 解压目录打开 `Achbit.exe`。
- **Linux 桌面端**　运行与架构匹配且已授予执行权限的 `.AppImage`，或解压 `.tar.gz` 包后执行 `./Achbit`。
- **Linux CLI 与 SSH Host**　没有桌面环境的服务器可下载 x64 或 arm64 [精简包](docs/distribution.md#linux-cli-与-ssh-host)及对应的 `.sha256` 文件。系统需提供 glibc 2.28+ 和 Node.js。解压后执行 `./achbit-cli --check-env` 检查环境。

桌面包自带运行时。系统依赖、更新和可用架构见[安装指南](docs/distribution.md#简体中文)。从 0.6.61 之前的版本升级时，旧数据和凭据保留在原处，默认不会自动导入。详见[数据目录](docs/distribution.md#产品标识与数据目录)。

</details>

## Agent Loop

**每个会话运行一个 Agent Loop。** 连接同一个 Host 时，你在桌面、CLI 和 TUI 看到的是同一份对话和执行记录。

以刚才的进度条为例，[Session](userspace/session-core) 把问题和可用工具发给模型。模型请求读取 `index.html`，[Kernel](crates/achbit-kernel-runtime) 检查权限、读取文件并记录结果。Session 把代码交回模型，模型就能根据 [`count / tasks.length`](examples/launch-checklist/index.html#L43) 解释分母，或按你的要求继续生成预览。遇到审批时，你可以查看具体操作，也可以取消运行。

长对话中，等当前任务结束后，用 `/focus <主题>` 围绕下一步要做的事总结已有进展。原始消息仍可查阅。[上下文窗口与摘要](docs/product/model-services.md#context-management)

| Loop 模式 | 适合的任务 | 可用能力 |
| --- | --- | --- |
| **极简** | 读代码、改公式、跑测试 | Read、当前平台的 Shell、Edit、Write |
| **Full** | 试用预览、生成文档、派单复核 | 基础工具，以及会话配置允许的计划、插件和委派 |

**答案是 50%。** 筛选只改变可见项，分母始终是四项。要亲手验证，可以接着说「保留原文件，另做一份可在回复中操作的预览」。在[交互预览](docs/product/interactive-previews.md)里勾选两项，切换筛选条件，读数保持 `2 / 4`。

<details>
<summary>从终端启动 · 极简对话、单次提问、全屏 TUI</summary>

配置模型后，在项目目录任选一条命令开始。

```sh
achbit --minimal -C .
achbit --minimal ask "解释这个项目的运行方式" -C .
achbit-tui -C .
```

`--minimal` 在新会话的首个任务前应用 `/simloop`。已有会话可用 `/simloop` 切到极简，`/fullloop` 恢复创建时的配置，原有权限和限制仍然生效。三个入口共用这个 Host 的模型连接。TUI 中用 `/sessions` 续聊，`/model` 选模型。

**指定模型与设置终端 PATH**

运行 `achbit-cli connections` 查看已保存的连接，把配置 ID 填入 `achbit-cli --model <profile-id> chat -C .`。

macOS 安装 PKG 后若找不到 `achbit`，运行 `~/.local/bin/achbit path install --shell zsh` 并重开终端。Windows Setup 会注册用户 PATH。用 `achbit path status` 检查当前终端和已保存的配置，用 `achbit path remove` 撤销注册。

</details>

## 插件

**把刚才的验证方法变成文件。** 在输入框键入 `@`，从候选项选中 **文档生成**，再发送「把三个验收步骤保存到 checklist.md」。在「产出」里打开文件，展开执行过程可核对写入记录。

<details>
<summary>看演示 · 9 秒，从选择插件到打开 checklist.md</summary>

[![选中文档生成插件，指定文件名，再打开 checklist.md 查看三条验收步骤。](assets/readme/plugins-zh.gif)](assets/readme/plugins-zh.gif)

</details>

- **选择能力**　从 **设置 → 插件 → 插件市场** 查看来源和许可，或在「全部」里导入 ZIP、目录或清单。[公共插件目录](https://github.com/Achbite/achbit-plugins/blob/main/README.zh-CN.md)
- **按需调用**　Agent 可以用 `plugin.search` 查找已启用的能力，用 `plugin.activate` 为下一次模型请求准备工具。选中或激活插件后，执行仍需通过权限检查。
- **开发扩展**　用 `SKILL.md` 提供工作方法，用 CLI 工具或托管服务执行操作，用界面插件展示结果。MCP 服务单独配置。[插件开发与协议](docs/plugins/README.md) · [界面扩展](docs/product/ui-plugins.md)

## 协作

只需**独立复核一次**时，请主 Agent 派一个子代理读代码即可。需要持续分工时，在左侧栏选择 **协作**（实验性），主对话会保持打开。项目可以复用团队模板，每个主对话分别管理成员、派单和会话总线。

1. 在「项目协作」卡片上点 **查看项目协作**。点「会话成员」旁的 **…**，展开「组织与依赖」下的 **管理成员**。点 **添加成员**，用内置 Achbit 创建一名测试员。
2. 在 **协作管理** 中点 **派单**，请测试员「独立读取 index.html，写出复现筛选行为的步骤和预期结果」。
3. 在 **会话总线** 跟踪交接。打开测试员的对话，展开执行过程，核对实际读取的文件与交付的步骤，再回到主对话验收。

<details>
<summary>看演示 · 14 秒，从添加测试员到查看复核结果</summary>

[![添加测试员，发出独立复核任务，在会话总线找到交付并查看成员的读取记录](assets/readme/team-zh.gif)](assets/readme/team-zh.gif)

</details>

也可在 **设置 → Agent 管理 → 添加外部 Agent** 配置 [Codex CLI、DeepSeek Harness 或 Pi](docs/product/external-agent-setup.md)。

## 继续探索

- **检查刷新后的状态**　选用支持图像输入的模型。按[完整示例](examples/launch-checklist/prompt.en.txt)在内置浏览器中打开原始 `index.html`，筛选、刷新，再截图检查勾选是否保留。[Computer Use](docs/product/computer-use.md) · [Chrome](plugins/chrome-devtools/README.md)
- **接着以前的工作**　搜索旧对话，从回答分支，或选中文字和页面区域就地批注。[阅读与批注](docs/product/conversation-reading.md) · [跨会话检索](docs/product/session-query.md)
- **核对文件修改**　在回答下方点 **查看变更**，切换文件、逐处核对修改。在 **设置 → 文件与预览 → 差异布局** 选择 **行内** 或 **并排**。[文件变更](docs/product/conversation-reading.md#reviewing-file-changes)
- **管理本地数据**　在 **设置 → 数据与存储** 扫描空间、管理归档和记忆。项目文件与对话记录保存在本地。提示词、选取的上下文和图片会发给所选模型服务，已连接的工具也可能访问外部服务。[执行环境与权限](docs/product/execution-environments.md)

[产品指南](docs/product/README.md) · [更多示例](examples/README.md) · [贡献指南](CONTRIBUTING.md)

## 从源码构建

已安装 Achbit？按[快速开始](#快速开始)连接模型并打开项目。

<details>
<summary>开发环境、构建命令与必验检查</summary>

安装 Git、GNU Make 和带 Buildx 的 Docker，启动 Docker 并使用 Linux 容器模式。Windows 请在已接入 Docker 的 WSL2 终端执行命令。macOS 的宿主构建通道还需要 Python 3。

在宿主机克隆开发分支，从仓库根目录进入开发环境。

```sh
git clone --branch Achbite-dev https://github.com/Achbite/Achbit.git
cd Achbit
make shell
```

`make shell` 会自动预检，首次运行时构建包含 Rust、Node.js 和 pnpm 的镜像，然后进入容器的 `/workspace`。下次仍用同一条命令。启动遇到问题时，可以在宿主机运行 `make docker-check`。如果端口 31246 已被占用，可用 `make shell ACHBIT_HOST_PORT=31346` 换一个端口。

在容器内运行[必验检查](docs/development.md#checks)。

```sh
bash ./test.sh required
```

要构建本机应用，在容器内运行 `bash ./build.sh`，然后在宿主机打开 `bin/` 下对应平台的程序。首次构建 Apple Silicon 版 macOS 应用前，请在 **Mac 宿主机** 安装 Xcode 命令行工具、仓库指定的 Rust 工具链以及带许可证的 Node.js（`^20.19.0`、`^22.12.0` 或 `>=23`）。如需自定义路径，请在启动构建桥前，在 Mac 上导出 `ACHBIT_MACOS_NODE_BIN` 和 `ACHBIT_MACOS_NODE_LICENSE`。然后执行一次 `bash scripts/setup-macos-signing.sh`。

制作安装器和压缩包请看[构建目标](docs/development.md#build-and-update)和 [Windows 签名](docs/development.md#windows-authenticode-signing)。镜像源、缓存与多工作树配置见[开发容器指南](docs/development.md#development-container)。

</details>

## 许可证

[软件代码](LICENSE)采用 MIT 许可。五只内置桌宠的图集和动画帧采用 [CC BY-NC 4.0](docs/product/composer-pet-art-license.md)，另允许在官方 Achbit 应用中使用，包括企业内部办公。

[致谢](ATTRIBUTION.md) · [第三方声明](THIRD_PARTY_NOTICES.md) · [引用信息](CITATION.cff)
