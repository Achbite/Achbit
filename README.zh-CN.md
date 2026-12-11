<p align="center">
  <img src="assets/brand/ac-mark.png" alt="Achbit AC 图标" width="112">
</p>
<p align="center">
  <a href="https://github.com/Achbite/Achbit/releases">下载</a> ·
  <a href="docs/product/deepseek.md">DeepSeek 接入</a> ·
  <a href="examples/README.md">示例</a> ·
  <a href="README.md" lang="en">English</a> · <strong>简体中文</strong>
</p>

# Achbit

Achbit 是一个本地优先的编程 Agent，提供桌面 GUI、TUI 和 CLI。在同一个会话中阅读和修改项目、运行命令、操作浏览器，再检查实际结果。

连接你选择的模型服务，通过 Skill、CLI 工具、MCP 和插件扩展能力。**AC** 图标取意于编程竞赛中的 “Accepted”。

[动态演示](#动态演示) · [快速开始](#快速开始) · [协作模式](#协作模式实验性) · [Computer Use](#computer-use) · [终端](#终端) · [插件](#插件) · [结构](#结构) · [构建](#从源码构建) · [文档](#文档)

## 动态演示

![Achbit 动态概览：项目会话、浏览器操作、GUI/TUI/CLI，以及模型与插件扩展](assets/readme/achbit-overview-zh.gif)

24 秒了解主要工作流，结合真实 Achbit 界面截图、浏览器交互示意与终端命令示例。[观看 / 下载 MP4](assets/readme/achbit-overview-zh.mp4) · [动画源文件](assets/readme/achbit-overview.html)

## 可以用它做什么

| 你要完成的工作 | Achbit 提供的能力 |
| --- | --- |
| **理解并修改项目** | 在同一个会话中阅读文件、编辑代码、运行命令并检查结果。 |
| **检查实际运行的界面** | 使用内置浏览器、Chrome DevTools MCP，或 macOS / Windows 原生工具观察应用、操作控件。[Computer Use →](#computer-use) |
| **在桌面或终端中工作** | GUI、TUI、CLI 共用会话与已保存的模型连接。[终端入口 →](#终端) |
| **选择模型服务** | 接入受支持的 API、本地 Ollama 或 Coding Plan，用模型配置保存端点与能力设置。[模型与服务 →](docs/product/model-services.md) |
| **带上自己的工具** | 添加 Skill、CLI 工具、MCP 服务、托管服务和界面模块，通过设置导入或更新插件 ZIP。[插件扩展 →](#插件) |
| **把任务和产出放在一起** | 在会话旁边查看文件、工具输出、浏览器预览和生成的交付物。[体验完整任务 →](examples/deepseek-browser-checklist/README.md) |

从一个小任务开始，在同一会话中按顺序完成以下步骤。**阅读项目 → 修改代码 → 打开页面 → 检查结果**。

## 快速开始

在 [Releases](https://github.com/Achbite/Achbit/releases) 下载对应平台的程序包。

| 平台 | 启动 Achbit |
| --- | --- |
| macOS Apple Silicon | 安装 `.pkg` 后打开 `~/Applications/Achbit.app`，或打开解压版中的 `Achbit.app`。 |
| Windows x64 | 运行 Setup 安装器，或打开 ZIP 解压目录中的 `Achbit.exe`。 |
| Linux | 运行对应架构并已授予执行权限的 `.AppImage`，或解压 tar 包后运行 `./Achbit`。 |

1. 打开 **设置 → 模型与服务**，添加 API 连接或受支持的订阅。[DeepSeek 配置 →](docs/product/deepseek.md)
2. 选择项目文件夹和模型。
3. 发送任务：**“阅读本项目的 README，说明代码入口，并引用你实际读过的文件。”**

![Achbit 项目、会话与工作区](assets/readme/achbit-workspace.png)

左侧管理项目与会话。工具结果保留在对话中，文件和浏览器预览可以在旁边打开。

程序包包含运行时。WebView2、Linux 桌面依赖和各版本提供的平台包见[安装与平台要求](docs/distribution.md#简体中文)。

从 0.6.61 起，应用数据目录、环境变量和集成标识统一使用 Achbit 名称。默认首次启动使用新数据目录，旧数据和凭据保留原处，不自动导入。自定义启动器或集成请参阅[数据目录说明](docs/distribution.md#产品标识与数据目录)。

## 协作模式（实验性）

需要多人分工时，可以在桌面端让中心 Agent 派单、汇总。每个主对话都有自己的成员和会话总线。

1. 打开主对话，点 Achbit 标志旁的 **协作**，右侧会打开 **项目协作**。面板收起时可点 **查看项目协作** 再次进入。
2. 在 **会话成员** 右上角点 **…**，展开 **组织与依赖** 旁的 **管理成员**，点 **添加成员**。填写名称和预期交付物，选好执行器后保存。新对话也可以直接 **添加成员** 或 **采用模板**。
3. 回到主对话发送目标，例如「请让文档复核员检查安装步骤，列出缺少的前置条件」。要亲自指定负责人，可以在 **协作管理** 点 **派单**。
4. 打开 **会话总线** 查看任务交接。点成员名字可以查看任务、工具调用和结果，再回主对话看中心 Agent 的汇总。

第一次可以直接用内置的 Achbit。需要 Codex CLI、DeepSeek Harness 或 Pi 时，先到 **设置 → Agent 管理 → 添加外部 Agent** 配置对应的执行器。

![在 Achbit 示例项目中切换协作、添加文档复核员并查看会话总线](assets/readme/collaboration-zh.gif)

[查看会话总线静态截图](assets/readme/collaboration-bus-zh.png)

## Computer Use

从代码继续走到实际界面。Achbit 可以在内置浏览器中打开项目页面、观察内容、操作控件并截取结果，也可以通过 Chrome DevTools MCP 或 macOS / Windows 原生桌面工具与应用交互。

试试 **[发布清单](examples/launch-checklist/README.md)** 示例项目：一个包含四项任务、筛选和进度保存的 HTML 页面，无需安装依赖或启动服务器。

> 在内置浏览器中打开 index.html，勾选两项任务，确认 2 / 4 和 50%，筛选已完成项目，然后重载，检查勾选是否保留。

将 `examples/launch-checklist` 打开为项目，使用其中的[完整提示词（英文）](examples/launch-checklist/prompt.en.txt)。要体验从查资料到生成作品的完整任务，可继续尝试 [DeepSeek 浏览器调研示例](examples/deepseek-browser-checklist/README.md)。

支持的平台、入口和权限见 [Computer Use](plugins/computer-use/README.md) 与 [Chrome 接入](plugins/chrome-devtools/README.md)。

## 终端

通过 macOS PKG 安装后，如果终端找不到 `achbit`，可运行 `~/.local/bin/achbit path install --shell zsh`，再新开终端。Windows Setup 已注册用户 PATH。用 `achbit path status` 区分注册配置与当前终端的生效状态；`achbit path remove` 撤销该注册。

```sh
achbit-cli connections
achbit-cli --model <profile-id> chat -C /path/to/project
achbit-tui -C /path/to/project
```

在项目目录中，按需要任选一种极简入口：

```sh
achbit --minimal -C .                       # 普通终端对话
achbit-tui --minimal -C .                   # 全屏对话
achbit --minimal ask "解释这个项目" -C .    # 一次性提问
```

`--minimal` 在新会话的首个任务前应用 `/simloop`，不改全局设置或权限。已有会话可用 `/simloop` 切入，或用 `/fullloop` 恢复该会话创建时的配置。

从 `connections` 复制保存的模型配置 ID。TUI 中使用 `/model` 选择模型，使用 `/sessions` 继续已有会话。GUI、TUI 和 CLI 共享连接与 Session 状态。解压版启动器见[分发说明](docs/distribution.md#简体中文)。

## 插件

在 **设置 → 插件 → 插件市场** 中，可以按分类浏览技能、界面插件、命令行工具和服务。点击 **安装并启用**，即可将目录中支持安装的 ZIP 安装到当前连接的 Host。展开详情可核对源码、许可和认证记录，也可从作者处下载插件。[公共插件目录](https://github.com/Achbite/achbit-plugins/blob/main/README.zh-CN.md)

打开 **设置 → 插件 → 全部 → 添加…**，选择外部插件 ZIP、目录或清单文件。Achbit 能识别 CLI 工具（`achbit-tool.json`）、托管服务（`achbit-service.json`）、展示模块（`achbit-ui.json`）与 Skill（`SKILL.md`）。MCP 服务沿用已有 MCP 设置。ZIP 由 Host 自动解压、验证并安装，可直接用于导入或更新。

插件遵循共享的发现、调用和资源释放协议。托管服务随启用启动，停用后释放进程和端口。兼容模型端点仍通过普通模型连接配置使用。任务工具与上下文在请求前装配，可选能力独立于主 Loop。

完整的制品布局、清单字段、stdin/stdout 合同、生命周期、文件传输和验证规则见 **[插件开发文档](docs/plugins/README.md)**。文档说明通用扩展协议，实验插件不会因此加入内置目录。

## 结构

| 组成 | 职责 |
| --- | --- |
| [Session](userspace/session-core) | 统一 Agent Loop，负责模型轮次、上下文、等待、取消和会话历史。 |
| [Kernel](crates/achbit-kernel-runtime) | 工具执行、权限、结果与资源生命周期。 |
| [GUI](userspace/gui)、[TUI](shells/tui)、[CLI](shells/cli) | 基于共享 Session 投影提供交互界面。 |
| [插件](plugins)与 Skill | 按任务发现和加载能力。 |

文件操作在依赖允许时并行执行。长命令保留运行状态，需要其结果的后续工作等待实际完成。Computer Use 也使用这套工具与会话生命周期。

## 从源码构建

安装 Docker 和 GNU Make。Windows 使用已启用 Docker 集成的 WSL2。macOS 原生打包还需要 Xcode Command Line Tools、仓库指定的 Rust 工具链和 Node.js。

在宿主机执行以下命令。

```sh
git clone https://github.com/Achbite/Achbit.git
cd Achbit
# 仅 macOS，首次构建前执行：
bash scripts/setup-macos-signing.sh
make shell
```

`make shell` 会在进入容器前自动检查并更新开发镜像。Dockerfile、入口脚本或镜像构建参数发生变化时，Docker 仅重建受影响的层，其余层直接复用缓存，无需另记镜像更新命令。

制作 Windows x64 标准 ZIP 和安装包时，先在宿主机准备一次[Windows 自签身份](docs/development.md#windows-authenticode-signing)，再进入容器。Mac、Linux 和 Windows 的 WSL2 均可复用同一份仓库外身份。

在容器内执行以下命令。

```sh
bash ./build.sh           # 生成开发宿主平台的可运行程序
bash ./test.sh required  # 标准检查
```

回到宿主机，打开 `bin/macos-arm64`、`bin/win64` 或对应 Linux 目录中的程序。需要压缩包和安装器时，执行 `bash ./build.sh --stage package`。单个平台、Debug 构建及验证说明见[开发指南](docs/development.md)。

## 文档

- [模型、订阅与用量](docs/product/model-services.md)
- [会话、设置与扩展](docs/product/operations.md)
- [插件开发与协议](docs/plugins/README.md)
- [工作区环境与权限](docs/product/execution-environments.md)
- [安装、更新与本地数据](docs/distribution.md#简体中文)
- [示例项目](examples/README.md)
- [贡献指南、issue 与 PR 模板和提交规范（英文）](CONTRIBUTING.md)

项目文件和会话记录保存在本地。提示词、选定的上下文和图片会发送给你配置的模型服务。已连接的工具也可能与各自服务通信。

## 许可证

软件代码采用 MIT 许可。五只内置桌宠的图集及动画帧采用 CC BY-NC 4.0，另明确允许在官方 Achbit 中正常使用，包括企业内部办公。[软件许可](LICENSE) · [桌宠美术许可](docs/product/composer-pet-art-license.md)

[致谢](ATTRIBUTION.md) · [第三方声明](THIRD_PARTY_NOTICES.md) · [引用信息](CITATION.cff)
