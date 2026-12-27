# 长文本渲染测试手册：从排版基础到工程实践

> **文档编号**：RL-DOC-2025-001\
> **适用对象**：前端排版引擎、Markdown 渲染器、对话输出组件\
> **文档版本**：v1.0.0（2025-06-18）\
> **内容规模**：约 5 万个非空白字符，包含示例代码和 Markdown 标记\
> **原样本许可协议**：[CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/)\
> **原作者**：RenderLab 文档组\
> **维护单位**：RenderLab 文档体验组\
> **测试改编**：Achbit 对话工作台使用本地图片和 HTML 归档，补充了复制、滚动与定位用例。改编样本沿用原许可。

欢迎使用《长文本渲染测试手册》。阅读进度 Reading progress 从第一段开始，先看标题，再试试脚注。这是一份专门为前端渲染能力评估而设计的长文本样本：它既是一篇可以通读的技术手册，也是一组集中展示 **Markdown**、*轻量富文本*、***HTML 预览***、`行内代码`、~~删除线~~、`==高亮标记==` 与数学公式的排版素材。文档从排版基础出发，依次覆盖列表、表格、代码、引用、脚注、链接、图片、公式、图表、富文本、接口文档、常见问题与压力测试内容，力求在接近真实技术文档的语境中，同时满足格式多样性与篇幅规模两方面的要求。

本文档的正文以简体中文为主，穿插英文术语、数字、符号、代码片段与少量从右向左书写的文字，用于观察不同字符集在中英文混排、换行、行高与字重变化下的表现。阅读时无需按顺序逐字阅读；你可以把它当作一份“格式清单”，在每一种结构出现的位置停下，检查渲染结果是否符合预期。若某个区块在你的渲染器中表现出错位、截断、横向溢出或样式丢失，请记录对应的章节号与截图，这会比笼统地反馈“长文本渲染有问题”更有助于定位原因。[^why-50k]

## 1. 使用说明与测试指引

先试试目录 Contents，再比较链接和标题的字重。

### 1.1 文档用途

本手册主要服务于以下三类场景：

1. **长文本滚动与性能测试**：在单条消息或单篇文档中连续渲染数万字，观察首屏时间、滚动帧率、内存占用以及虚拟列表的回收行为。
2. **多格式兼容性测试**：集中验证标题、强调、列表、表格、代码高亮、引用、脚注、链接、图片、公式、Mermaid 图表及内嵌 HTML 等语法能否被正确解析。
3. **排版与可读性评估**：检查中英文混排间距、标点悬挂、表格换行、代码块横向滚动、超长 URL 折行、图片自适应与暗色主题对比度等细节。

> [!NOTE]
> 本文档中的机构、产品、接口、数据与案例均为虚构内容，仅用于排版测试，不构成任何真实的技术建议或商业承诺。文中带有序号的公式、代码与表格均可直接复制到你的测试环境中使用。

### 1.2 推荐测试步骤

- [x] 使用桌面端宽屏（建议宽度不小于 1280px）打开文档，确认目录、表格与代码块布局正常。
- [x] 将窗口逐步收窄至平板与手机宽度，观察表格是否出现横向滚动、代码块是否自动换行、图片是否等比缩放。
- [ ] 在浅色主题与深色主题之间切换，检查分隔线、引用背景、代码高亮与提示框的对比度。
- [ ] 快速滚动到文档中部与底部，记录是否出现白屏闪烁、明显掉帧或滚动位置跳动。
- [ ] 尝试复制一个多行代码块、一个跨行表格与一个数学公式，检查剪贴板输出是否保留结构。
- [ ] 打开页面内查找，分别搜索“渲染”“RENDER-2048”“∑”与“🚀”，确认长文档中的搜索与高亮定位准确。
- [ ] 在移动端测试长按选择、拖拽选择与折叠面板的展开行为。
- [ ] 记录渲染完成耗时、最大内存占用与异常日志，作为后续回归对比的基线。

### 1.3 测试维度速览

| 维度 | 关键检查点 | 高风险格式 | 建议观察指标 |
| :--- | :--- | :--- | :--- |
| 文本样式 | 粗体、斜体、删除线、高亮、上下标是否叠加正确 | 强调嵌套、HTML 标签 | 字重、行高、颜色对比度 |
| 结构层级 | 标题 1–6 级、列表嵌套、引用嵌套是否清晰 | 五级标题、深层列表 | 缩进、左侧留白、锚点 |
| 表格 | 列宽分配、超长单元格、对齐方式、横向滚动 | 9 列宽表、合并换行 | 溢出、表头吸顶 |
| 代码 | 语法高亮、横向滚动、行号、复制按钮 | 超长单行、Diff 片段 | 滚动条、主题配色 |
| 媒体 | 图片缩放、加载失败占位、链接样式 | 工作区图片、缺图 | CLS、alt 文本显示 |
| 数学与图表 | LaTeX 渲染、Mermaid 布局与缩放 | 矩阵、序列图 | 字号、溢出、重绘 |
| 性能 | 首屏、滚动、内存、交互响应 | 第 11–13 章长区块 | FPS、内存峰值、TTI |

> [!TIP]
> 建议至少准备 Chromium、WebKit 与 Gecko 三个内核各一个版本进行交叉验证。不同内核在 `position: sticky`、软换行、`ruby` 注音、数学字体加载与滚动锚定上的行为常有差异，单一环境通过并不代表全平台一致。

### 1.4 目录

在 Markdown 文件阅读器中用目录检查标题跳转。在对话正文中用第一段的脚注检查往返定位，第 10 章的内嵌预览需要随对话提供的归档。

- [1. 使用说明与测试指引](#1-使用说明与测试指引)
  - [1.1 文档用途](#11-文档用途)
  - [1.2 推荐测试步骤](#12-推荐测试步骤)
  - [1.3 测试维度速览](#13-测试维度速览)
- [2. 排版与文本样式](#2-排版与文本样式)
- [3. 列表与层级结构](#3-列表与层级结构)
- [4. 表格与数据展示](#4-表格与数据展示)
- [5. 代码与语法高亮](#5-代码与语法高亮)
- [6. 引用、提示与脚注](#6-引用提示与脚注)
- [7. 链接、图片与媒体](#7-链接图片与媒体)
- [8. 数学公式与科学符号](#8-数学公式与科学符号)
- [9. 图表与可视化](#9-图表与可视化)
- [10. 富文本与 HTML 混排](#10-富文本与-html-混排)
- [11. 接口文档与结构化数据](#11-接口文档与结构化数据)
- [12. 长文本压力测试](#12-长文本压力测试)
- [13. 常见问题](#13-常见问题)
- [14. 附录](#14-附录)

### 1.5 阅读约定

正文中出现的 `RENDER-2048`、`viewport-fit`、`line-clamp` 等以行内代码呈现的内容表示配置项、错误码或标识符；出现在行首的 `>` 表示引用；`---` 表示分隔线。脚注以上标序号形式出现在句末，例如“不同渲染器的软换行规则并不一致[^gfm]”。数学公式采用 LaTeX 语法书写，例如行内公式 $E = mc^2$ 与独立公式块。若你的渲染环境不解析脚注，请直接忽略句末的上标编号。

## 2. 排版与文本样式

同一句话里，强调 **Review changes** 和普通文本的间距应自然。

### 2.1 标题层级

标题是长文档的骨架。下面依次展示从三级到六级的标题在正文中的视觉层次，以及与前后段落的间距关系：

#### 2.1.1 四级标题：段落节奏

#### 2.1.2 四级标题：字号与字重

##### 2.1.2.1 五级标题：更细的层级

##### 2.1.2.2 五级标题：用于规范条目

###### 2.1.2.2.1 六级标题：最小层级仍应可读

普通正文段落与标题之间的间距通常由渲染器统一控制。一个常见的问题是，越深的标题在视觉上越容易与加粗正文混淆；因此好的排版系统会同时调整字号、字重、颜色与上下留白，而不是单纯缩小字体。下面的段落用于观察标题之后的正文起始位置是否稳定。

### 2.2 强调与行内样式

这一段集中演示行内样式：**加粗文字**、*斜体文字*、***加粗斜体***、~~删除线文字~~、`==高亮扩展写法==`、`行内代码`、`Ctrl` + `Shift` + `P`、H₂O、$x^2$、CSS 以及普通文本。混合使用时应当注意嵌套边界，例如 **加粗中包含 `代码` 与 *斜体***，又如 ~~删除线中包含 **加粗**~~。一些渲染器对连续星号的处理并不一致，所以文档里还特意保留了 ****四个星号**** 与 \*转义星号\* 两种写法供对照。

在中文语境里，标点符号同样是排版的一部分：全角逗号、句号、顿号、分号、冒号、问号与感叹号应当与汉字保持协调；英文括号 (like this)、方括号 [like this]、花括号 `{}` 与书名号《渲染测试手册》混排时，不应出现明显的基线跳动。数字方面，请检查 0、1、2、3、4、5、6、7、8、9 的字形，以及 12,345,678.90、-0.005%、+86 1XX-XXXX-0000、2025-06-18T08:30:00+08:00 等常见格式是否被错误识别为链接或强调。

### 2.3 长段落与换行

下面是一段较长的连续中文段落，用于观察自动换行、行高、两端对齐以及段首缩进（如有）的处理效果：在真实的中文技术文档里，一个段落往往同时包含多个从句、限定条件与补充说明，长度可达三五百字。排版引擎需要在每个汉字之间寻找合法断点，同时避免把标点放在行首，也要避免英文单词、数字与单位被拆开。对于浏览器而言，默认的换行策略通常足够处理纯中文文本，但当段落里混入较长的英文术语、URL 或代码标识符时，就可能出现溢出容器的情况。此时可以通过 `overflow-wrap: anywhere`、`word-break: break-word` 或插入零宽空格等方式改善，但过度使用零宽字符又会影响复制与搜索。因此，一份合适的长文本样本应当同时提供普通段落、含长英文单词的段落以及含超长链接的段落，让测试者能够分别验证这些策略是否生效。

这一段用来检查软换行与硬换行的区别。第一行结尾有反斜杠，因此应当在此处换行：\
这是硬换行之后的第二行。第一行结尾没有特殊符号时，渲染器通常会把它们合并为同一段：这是合并之后的文本，不应出现额外断行。在 HTML 源码中，同样的位置写作 `<br>`。连续多个空格是否保留也是常见差异点，例如“多个        空格”与普通“多个 空格”在不同渲染器中的表现可能不同；同样，制表符在正文中通常会被折叠为单个空格。段落中插入的表情符号 🚀 🧪 🎨 📚 ✨ 🧭 🛠️ 应当以彩色字形或单色字形稳定显示，不应撑破行高。

这一段包含一个特别长的英文标识符用于测试折行：`RenderPipelineConfigurationWithVeryLongNameThatShouldWrapOrScrollInsideInlineCodeWithoutBreakingTheLayoutOfTheSurroundingParagraph`，以及一个没有空格的连续数字串 12345678901234567890123456789012345678901234567890。紧随其后的是一个超长 URL：https://renderlab.example.com/docs/rendering/pipeline/configuration?source=long-text-test&theme=dark&locale=zh-CN&highlight=markdown%2Chtml%2Clatex&utm_campaign=render-benchmark-2025 。在窄屏下，链接与长标识符应当能够折行或局部滚动，而不是把整页宽度撑开。

### 2.4 转义、符号与双向文本

Markdown 允许使用反斜杠转义特殊字符。下面一行中的符号都应当按字面显示，而不是被解析为格式：\*不是斜体\*、\*\*不是粗体\*\*、\`不是代码\`、\[不是链接\](#example)、\# 不是标题、\> 不是引用。此外，常见的特殊符号包括：© ® ™ § ¶ † ‡ • … — – ± × ÷ ≠ ≤ ≥ ≈ ∞ ∑ ∏ √ ∫ ∂ Δ Ω α β γ δ θ λ μ π σ φ ω。中文标点示例：《书名号》、「直角引号」、『双直角引号』、【方头括号】、〈单书名号〉。

双向文本混排测试：English text mixed with العربية (Arabic), עברית (Hebrew), and 中文。数字 123 与标点 (test) 在从右向左的句子中应当保持正确的视觉顺序。若渲染器不支持双向算法，这一行可能出现标点位置异常，这是已知的平台差异，不影响其余内容的评估。

---

#### 2.4.1 分隔线与留白

上方是一条水平分隔线。分隔线前后应当保留与正文一致的段间距。下面连续放置三条不同写法的分隔线，用来确认它们渲染效果一致：

---

***

___

#### 2.4.2 大小写与字体族

英文大小写测试：The quick brown fox jumps over the lazy dog. THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG. camelCase, PascalCase, snake_case, kebab-case, SCREAMING_SNAKE_CASE。数字与字母易混淆测试：0O、1lI、5S、8B、2Z。等宽字体测试：`iI1lL0O`。

> 这是一段仅包含一句话的独立引用，用于观察引用块在章节末尾的间距。

## 3. 列表与层级结构

检查列表层级 Nested lists，折行后第二行应与本项正文对齐。

### 3.1 无序列表

无序列表用于并列条目，下面演示三层嵌套与不同标记符号混用：

- 一级条目：渲染引擎
  - 二级条目：解析器
    - 三级条目：Markdown 解析
    - 三级条目：HTML 净化
  - 二级条目：布局引擎
    - 三级条目：块级布局
    - 三级条目：行内布局
- 一级条目：样式系统
  + 二级条目：主题变量（使用加号作为标记）
    * 三级条目：颜色令牌（使用星号作为标记）
    * 三级条目：间距令牌
  + 二级条目：暗色模式
- 一级条目：交互层
  1. 在混合列表中，无序条目下可以嵌套有序列表
  2. 有序列表的编号应当独立于父级
  3. 嵌套层级过深时应考虑改为小标题

### 3.2 有序列表

下面这个有序列表从数字 3 开始，用于检查 `start` 属性是否被保留：

3. 第三步：准备测试环境
4. 第四步：导入样本数据
   1. 导入标题数据
   2. 导入表格数据
      - 注意检查表头对齐
      - 注意检查空单元格
   3. 导入代码片段
5. 第五步：执行渲染
6. 第六步：记录结果

### 3.3 包含多类块的列表项

- **列表项中的引用**：下面的引用块缩进在列表项内，应当与列表文字左对齐或保持合理缩进。

  > 渲染不是把字符串拼接成标签，而是把结构映射为可读的界面。

  引用结束后，同一列表项内还可以继续写正文段落，用来检查段间距。

- **列表项中的代码**：

  ```js
  const blocks = document.querySelectorAll('[data-block]');
  blocks.forEach((block) => {
    block.dataset.rendered = 'true';
  });
  ```

- **列表项中的表格**：

  | 检查项 | 结果 |
  | --- | --- |
  | 列表符号 | 与代码块左边界对齐 |
  | 换行 | 段落不超出容器 |

- **列表项中的链接与行内样式**：详见 [第 4 章](#4-表格与数据展示)，关键类名为 `render-block`，注意 *斜体* 与 **粗体** 不应破坏列表缩进。

### 3.4 任务列表

- [x] 确认标题层级 H1–H6 全部存在
- [x] 确认加粗、斜体、删除线、高亮、上下标可正常显示
- [x] 确认无序列表、有序列表、嵌套列表与混合列表缩进正确
- [x] 确认任务列表的复选框可区分已完成与未完成状态
- [ ] 确认任务列表项中存在多行文本时，第二行与首行文字对齐（复选框左侧悬挂）
- [ ] 确认嵌套任务列表的缩进层级清晰
  - [x] 子任务：检查已完成状态的颜色对比度
  - [ ] 子任务：检查复选框在深色主题下的可见性
- [ ] 确认超长任务列表项不会被截断：这是一个很长的任务列表项，用来观察文字在复选框右侧自动换行之后，第二行是否仍然与第一行的文字起始位置对齐，而不是退回到复选框下方。为了达到测试目的，这里继续补充文字，使该条目在常见的 720px 内容宽度下至少换成两行甚至三行。
- [ ] 确认任务列表后的普通段落间距正常

普通段落出现在任务列表之后，应当与列表保持清晰的间隔。若渲染器开启了“紧凑列表”模式，相邻段落与列表之间的间距可能变窄，需要人工判断是否仍可接受。

### 3.5 长列表与缩进稳定性

下面是一组较长的条目，用于检查滚动过程中列表缩进是否稳定，同时覆盖中英文混排、数字编号与 emoji：

1. 解析阶段：按块解析标题、段落、列表、引用、表格与代码围栏。
2. 解析阶段：识别行内语法，包括强调、链接、图片、脚注与数学公式。
3. 净化阶段：过滤危险标签与事件属性，保留白名单内的 HTML。
4. 布局阶段：为表格计算列宽，为代码块启用横向滚动，为图片预留宽高比。
5. 渲染阶段：按块提交更新，避免整篇文档一次性重排。
6. 高亮阶段：按语言加载词法规则，无法识别时回退为纯文本。
7. 公式阶段：加载数学字体与排版引擎，按需渲染独立公式块。
8. 图表阶段：为 Mermaid 图表分配容器尺寸，并在字体加载后重绘。
9. 交互阶段：处理折叠面板、目录跳转、代码复制与图片预览。
10. 可访问性阶段：检查标题层级、图片替代文本、表格标题与键盘焦点顺序。
11. 性能阶段：记录首次内容绘制、最大内容绘制与长任务数量。
12. 回归阶段：在三种浏览器内核与两种主题下重复以上检查。
13. 兼容阶段：确认旧版渲染器在遇到未知语法时能够安全降级为文本。
14. 验收阶段：由设计、前端与内容三方共同确认无阻断问题。
15. 发布阶段：归档样本、截图、性能报告与问题清单。

## 4. 表格与数据展示

在窄窗口把表格横向滚动到最后一列 Last column。

### 4.1 基础表格

| 序号 | 格式名称 | 语法示例 | 渲染预期 | 优先级 |
| :---: | :--- | :--- | :--- | :---: |
| 1 | 标题 | `## 标题` | 字号与字重逐级递减 | P0 |
| 2 | 强调 | `**文本**` | 字重增加且不改变行高 | P0 |
| 3 | 删除线 | `~~文本~~` | 贯穿线位于文字中部偏上 | P1 |
| 4 | 行内代码 | `` `code` `` | 等宽字体与浅色背景 | P0 |
| 5 | 脚注 | `[^id]` | 上标编号并可跳转到文末 | P2 |

### 4.2 对齐方式

| 左对齐 | 居中对齐 | 右对齐 | 默认对齐 |
| :--- | :---: | ---: | --- |
| alpha | beta | 1,024 | 默认样式 |
| 一段较长的左对齐文本 | 中 | 3.1415926 | 无显式标记 |
| `inline-code` | **粗体** | *斜体* | [链接](#4-表格与数据展示) |

### 4.3 宽表格与单元格内换行

下表包含 9 列，在窄屏下应当出现横向滚动容器，而不是挤压文字或撑破页面：

| 区块 ID | 名称 | 类型 | 状态 | 负责人 | 更新时间 | 预计耗时 | 风险等级 | 备注 |
| :--- | :--- | :--- | :---: | :--- | :--- | ---: | :---: | :--- |
| RENDER-001 | 标题层级 | 排版 | 已完成 | 林知远 | 2025-05-02 | 0.5 人日 | 低 | 无 |
| RENDER-002 | 强调嵌套 | 行内样式 | 已完成 | 周予安 | 2025-05-03 | 1 人日 | 中 | 需覆盖 `***` 与 `___` |
| RENDER-003 | 深层列表 | 结构 | 进行中 | 苏禾 | 2025-05-05 | 1.5 人日 | 中 | 混合标记与缩进测试 |
| RENDER-004 | 宽表格滚动 | 数据展示 | 待验证 | 陈屿 | 2025-05-07 | 2 人日 | 高 | 9 列宽度，窄屏横向滚动 |
| RENDER-005 | 代码高亮 | 代码 | 进行中 | 许嘉木 | 2025-05-08 | 3 人日 | 高 | 超长单行与未知语言回退 |
| RENDER-006 | 数学公式 | 公式 | 待验证 | 沈青 | 2025-05-10 | 2.5 人日 | 高 | 矩阵与多行公式，字体加载前后抖动 |
| RENDER-007 | Mermaid 图表 | 图表 | 已完成 | 陆行舟 | 2025-05-12 | 2 人日 | 中 | 自适应宽度与重绘 |
| RENDER-008 | 内嵌 HTML | 富文本 | 已完成 | 顾南 | 2025-05-13 | 1 人日 | 中 | 白名单与 XSS 过滤 |
| RENDER-009 | 长文本滚动 | 性能 | 待验证 | 白露 | 2025-05-15 | 5 人日 | 高 | 长文连续滚动与虚拟列表对比 |

### 4.4 表格中的转义与混合格式

| 场景 | 写法 | 说明 |
| :--- | :--- | :--- |
| 单元格内竖线 | `A \| B` | 需要转义，否则会被当作分列 |
| 单元格内代码 | `` `a \| b` `` | 代码中的竖线同样需要处理 |
| 单元格内链接 | [渲染规范](#10-富文本与-html-混排) | 链接颜色应与正文可区分 |
| 空单元格 |  | 下一行应为空 |
| 行内强调 | **中文** 和 `inline code` | 主题切换时注意对比度 |
| 多行内容 | 将这一列收窄，观察同一单元格内中文、英文和 `renderDocument` 的自然折行 | 保留表头对齐 |

### 4.5 浏览器兼容性矩阵

| 特性 | Chromium 120+ | Firefox 120+ | Safari 17+ | 降级策略 |
| :--- | :---: | :---: | :---: | :--- |
| 表格横向滚动 | ✅ | ✅ | ✅ | 外层容器 `overflow-x: auto` |
| `position: sticky` 表头 | ✅ | ✅ | ✅ | 不支持时保持普通表头 |
| 数学公式 | ✅ | ✅ | ✅ | 加载失败显示 LaTeX 源码 |
| Mermaid 图表 | ✅ | ✅ | ✅ | 显示纯文本流程图或折叠 |
| `ruby` 注音 | ✅ | ✅ | ✅ | 退化为括号注音 |
| `details` 折叠 | ✅ | ✅ | ✅ | 内容默认展开 |
| CSS `line-clamp` | ✅ | ✅ | ✅ | 退化为普通截断 |
| 图片 `aspect-ratio` | ✅ | ✅ | ✅ | 使用 padding 占位 |
| 脚注回跳 | ✅ | ✅ | ✅ | 仅显示脚注文本 |
| 复制代码 | ✅ | ✅ | ✅ | 提供手动选择 |

### 4.6 数据表格：性能采样

| 样本 | 字数 | 区块数 | 首屏耗时 (ms) | 完整渲染 (ms) | 滚动 FPS | 内存峰值 (MB) |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| 短文本基线 | 1,000 | 24 | 38 | 52 | 60 | 42 |
| 中等文本 | 10,000 | 186 | 74 | 148 | 59 | 68 |
| 本文档（桌面） | 50,000+ | 640+ | 96 | 315 | 58 | 124 |
| 本文档（移动） | 50,000+ | 640+ | 142 | 520 | 54 | 156 |
| 图表密集样本 | 30,000 | 420 | 180 | 760 | 49 | 210 |
| 表格密集样本 | 30,000 | 310 | 110 | 430 | 56 | 138 |

> 以上数据为示意值，实际结果受设备性能、渲染器实现、缓存状态与字体加载时机影响。测试时应固定浏览器版本、关闭无关扩展，并重复测量三次取中位数。

## 5. 代码与语法高亮

选择一段代码并点击复制 Copy，核对换行和缩进。

### 5.1 行内代码

行内代码使用反引号包裹，例如 `npm run build`、`const x = 1;`、`overflow-wrap: anywhere` 与路径 `/docs/rendering/pipeline`。当内容本身包含反引号时，可以使用双反引号：`` `inline code with backtick` ``；当内容以反引号开头或结尾时，需要在两侧各留一个空格，例如 `` ` ``。行内代码在中文行文中应当保持与正文基线协调，不应导致行高突然增大；较长的行内代码应允许在必要时折行或横向滚动。以下是一些混淆测试：`` `a` ``、``` ``b`` ```、`<div>`、`a > b && c < d`、`a|b`、`a\b`。

### 5.2 JavaScript 高亮

```javascript
// 一个用于演示语法高亮与长代码块的微型调度器
const state = {
  queue: [],
  running: false,
  rendered: new Set(),
};

export async function enqueue(blocks, options = {}) {
  const { concurrency = 2, onProgress = () => {} } = options;
  state.queue.push(...blocks.filter((block) => !state.rendered.has(block.id)));

  if (state.running) return;
  state.running = true;

  const worker = async () => {
    while (state.queue.length > 0) {
      const block = state.queue.shift();
      try {
        const html = await renderBlock(block, { sanitize: true });
        state.rendered.add(block.id);
        onProgress({ id: block.id, html, done: state.rendered.size });
      } catch (error) {
        console.error(`[render] block ${block.id} failed:`, error);
      }
    }
  };

  await Promise.all(Array.from({ length: concurrency }, () => worker()));
  state.running = false;
}

async function renderBlock(block, config) {
  if (block.type === 'code') return highlight(block.source, block.lang);
  if (block.type === 'math') return typesetMath(block.source, config);
  return sanitize(block.source);
}
```

### 5.3 Python 高亮

```python
from dataclasses import dataclass, field
from typing import Iterable

@dataclass
class DocumentBlock:
    block_id: str
    kind: str
    source: str
    children: list["DocumentBlock"] = field(default_factory=list)

    def visible_chars(self) -> int:
        return sum(1 for ch in self.source if not ch.isspace())

def summarize(blocks: Iterable[DocumentBlock]) -> dict[str, int]:
    """统计不同类型区块的数量与非空白字符数。"""
    result: dict[str, int] = {"count": 0, "chars": 0}
    for block in blocks:
        result["count"] += 1
        result["chars"] += block.visible_chars()
    return result

if __name__ == "__main__":
    sample = [DocumentBlock("b-1", "paragraph", "渲染测试"), DocumentBlock("b-2", "table", "| a | b |")]
    print(summarize(sample))
```

### 5.4 JSON 与 YAML

```json
{
  "name": "render-benchmark",
  "version": "1.0.0",
  "private": true,
  "engines": { "node": ">=18.0.0" },
  "render": {
    "theme": "auto",
    "codeTheme": "github-dark",
    "math": { "enabled": true, "engine": "katex", "macros": { "\\RR": "\\mathbb{R}" } },
    "mermaid": { "enabled": true, "securityLevel": "strict" },
    "tables": { "stickyHeader": true, "wrap": false },
    "sanitize": {
      "allowedTags": ["details", "summary", "kbd", "mark", "ruby", "sub", "sup", "br"],
      "allowedAttributes": ["class", "title", "open", "lang"]
    }
  },
  "scripts": {
    "dev": "vite --host 0.0.0.0",
    "build": "vite build && tsc --noEmit",
    "test": "vitest run --reporter=verbose",
    "benchmark": "node scripts/benchmark.mjs --words 50000"
  }
}
```

```yaml
pipeline:
  name: long-text-rendering
  trigger:
    branches: [main, release/*]
  stages:
    - id: parse
      image: node:20-alpine
      commands:
        - npm ci --frozen-lockfile
        - npm run build
    - id: verify
      image: mcr.microsoft.com/playwright:v1.44.0-jammy
      commands:
        - npx playwright test --project=chromium --project=webkit
      environment:
        RENDER_TARGET_CHARS: "50000"
        THEME_MODE: "auto"
  artifacts:
    - path: reports/
      expire_in: 14 days
```

### 5.5 SQL、Bash、HTML 与 CSS

```sql
SELECT
  block_id,
  kind,
  COUNT(*) AS total,
  ROUND(AVG(render_ms), 2) AS avg_render_ms,
  MAX(render_ms) AS max_render_ms
FROM render_events
WHERE created_at >= TIMESTAMP '2025-05-01 00:00:00'
  AND kind IN ('table', 'code', 'math', 'mermaid')
GROUP BY block_id, kind
HAVING COUNT(*) > 3
ORDER BY avg_render_ms DESC
LIMIT 20;
```

```bash
#!/usr/bin/env bash
set -euo pipefail

TARGET="${1:-50000}"
OUT="${2:-./dist/render-test.md}"

echo "Generating ${TARGET} characters -> ${OUT}"
mkdir -p "$(dirname "$OUT")"
node scripts/generate.mjs --target "$TARGET" --out "$OUT" --formats md,html,json

# 统计非空白字符数，并检查文件是否完整生成
python3 - "$OUT" <<'PY'
import pathlib, sys
text = pathlib.Path(sys.argv[1]).read_text(encoding="utf-8")
print(f"total={len(text)} visible={sum(not c.isspace() for c in text)}")
PY

echo "Done."
```

```html
<figure class="render-card" data-theme="auto">
  <img src="data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHdpZHRoPSI2NDAiIGhlaWdodD0iMTYwIiB2aWV3Qm94PSIwIDAgNjQwIDE2MCIgcm9sZT0iaW1nIiBhcmlhLWxhYmVsPSJSZW5kZXJMYWIgcmVuZGVyaW5nIHBpcGVsaW5lIj4KICA8ZGVmcz4KICAgIDxsaW5lYXJHcmFkaWVudCBpZD0iYmciIHgxPSIwIiB5MT0iMCIgeDI9IjEiIHkyPSIxIj4KICAgICAgPHN0b3Agb2Zmc2V0PSIwIiBzdG9wLWNvbG9yPSIjZTdmNWZmIi8+CiAgICAgIDxzdG9wIG9mZnNldD0iMSIgc3RvcC1jb2xvcj0iI2Y4ZjBmYyIvPgogICAgPC9saW5lYXJHcmFkaWVudD4KICA8L2RlZnM+CiAgPHJlY3QgeD0iMSIgeT0iMSIgd2lkdGg9IjYzOCIgaGVpZ2h0PSIxNTgiIHJ4PSIxNCIgZmlsbD0idXJsKCNiZykiIHN0cm9rZT0iIzE5NzFjMiIgc3Ryb2tlLXdpZHRoPSIyIi8+CiAgPHRleHQgeD0iMjQiIHk9IjMyIiBmb250LWZhbWlseT0ic2Fucy1zZXJpZiIgZm9udC1zaXplPSIxNCIgZm9udC13ZWlnaHQ9IjcwMCIgZmlsbD0iIzE4NjRhYiI+UmVuZGVyTGFiIMK3IExvbmctVGV4dCBSZW5kZXJpbmcgUGlwZWxpbmU8L3RleHQ+CiAgPGcgZm9udC1mYW1pbHk9InNhbnMtc2VyaWYiIGZvbnQtc2l6ZT0iMTMiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGZpbGw9IiMxYzJiM2EiPgogICAgPHJlY3QgeD0iMjQiIHk9IjU4IiB3aWR0aD0iMTIwIiBoZWlnaHQ9IjUyIiByeD0iOCIgZmlsbD0iI2ZmZmZmZiIgc3Ryb2tlPSIjNzRjMGZjIi8+CiAgICA8dGV4dCB4PSI4NCIgeT0iODkiPk1hcmtkb3duPC90ZXh0PgogICAgPHJlY3QgeD0iMTg0IiB5PSI1OCIgd2lkdGg9IjEyMCIgaGVpZ2h0PSI1MiIgcng9IjgiIGZpbGw9IiNmZmZmZmYiIHN0cm9rZT0iIzc0YzBmYyIvPgogICAgPHRleHQgeD0iMjQ0IiB5PSI4OSI+UGFyc2U8L3RleHQ+CiAgICA8cmVjdCB4PSIzNDQiIHk9IjU4IiB3aWR0aD0iMTIwIiBoZWlnaHQ9IjUyIiByeD0iOCIgZmlsbD0iI2ZmZmZmZiIgc3Ryb2tlPSIjNzRjMGZjIi8+CiAgICA8dGV4dCB4PSI0MDQiIHk9Ijg5Ij5MYXlvdXQ8L3RleHQ+CiAgICA8cmVjdCB4PSI1MDQiIHk9IjU4IiB3aWR0aD0iMTEyIiBoZWlnaHQ9IjUyIiByeD0iOCIgZmlsbD0iI2ZmZmZmZiIgc3Ryb2tlPSIjMmY5ZTQ0Ii8+CiAgICA8dGV4dCB4PSI1NjAiIHk9Ijg5Ij5SZW5kZXI8L3RleHQ+CiAgPC9nPgogIDxnIHN0cm9rZT0iIzQ5NTA1NyIgc3Ryb2tlLXdpZHRoPSIyIiBmaWxsPSJub25lIj4KICAgIDxwYXRoIGQ9Ik0xNDggODQgSDE4MCBNMTg4IDg0IEgxODAgTTE4MCA4NCBsNiAtNSBNMTgwIDg0IGw2IDUiLz4KICAgIDxwYXRoIGQ9Ik0zMDggODQgSDM0MCBNMzQ4IDg0IEgzNDAgTTM0MCA4NCBsNiAtNSBNMzQwIDg0IGw2IDUiLz4KICAgIDxwYXRoIGQ9Ik00NjggODQgSDUwMCBNNTA4IDg0IEg1MDAgTTUwMCA4NCBsNiAtNSBNNTAwIDg0IGw2IDUiLz4KICA8L2c+CiAgPHRleHQgeD0iMzIwIiB5PSIxMzgiIGZvbnQtZmFtaWx5PSJzYW5zLXNlcmlmIiBmb250LXNpemU9IjEyIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBmaWxsPSIjNDk1MDU3Ij5ibG9ja3MgwrcgdGFibGVzIMK3IGNvZGUgwrcgcXVvdGVzIMK3IG1hdGggwrcgZGlhZ3JhbXMgwrcgaHRtbDwvdGV4dD4KPC9zdmc+" alt="RenderLab 渲染流程示意图" width="640" height="160" />
  <figcaption>
    <strong>图 5-1</strong>：从文本输入到界面输出的简化流程。图像数据直接写入源码，复制整段时应保留完整的长属性。
  </figcaption>
</figure>
```

```css
.render-surface {
  max-width: 76ch;
  margin-inline: auto;
  padding: clamp(16px, 3vw, 40px);
  font-family: "Source Han Sans SC", "PingFang SC", system-ui, sans-serif;
  font-size: clamp(15px, 0.55vw + 13px, 17px);
  line-height: 1.75;
  text-wrap: pretty;
  overflow-wrap: anywhere;
  color-scheme: light dark;
}
```

### 5.6 Diff 片段

```diff
--- a/src/renderer/table.ts
+++ b/src/renderer/table.ts
@@ -18,9 +18,12 @@ export function measureColumns(cells: Cell[], width: number) {
-  const columns = cells.length / rows.length;
-  return Math.floor(width / columns);
+  const columnCount = Math.max(...rows.map((row) => row.length));
+  const minColumnWidth = 96;
+  const available = Math.max(width, columnCount * minColumnWidth);
+  return {
+    columnCount,
+    columnWidth: Math.floor(available / columnCount),
+    scrollable: available > width,
+  };
 }
```

### 5.7 超长单行、纯文本与未知语言

下面这个代码块包含一行超过 260 个字符的压缩代码，用于验证代码块在禁用自动换行时是否出现横向滚动条，以及复制按钮能否复制完整内容：

```js
!function(e,t){"object"==typeof exports&&"undefined"!=typeof module?t(exports):"function"==typeof define&&define.amd?define(["exports"],t):t((e=e||self).RenderMicro={})}(this,function(e){e.version="0.4.2",e.render=function(e,t){var n=document.createElement("div");return n.className="rm-root",n.innerHTML=t||e||"",n.dataset.ready="true",n.setAttribute("aria-live","polite"),n};});
```

```text
+--------------------------------------------------------------+
|  RenderLab Long Text Stress Fixture  |  plain text block      |
+--------------------------------------------------------------+
|  tabs:		tab after tab   |   trailing spaces:          |
|  box drawing: ┌─┬─┐ └─┴─┘ ╔═╦═╗ ╚═╩═╝ → ← ↑ ↓ ✓ ✗          |
+--------------------------------------------------------------+
```

```
这是一个没有语言标记的围栏代码块。
第一行：渲染器不应擅自套用高亮配色。
第二行：保留换行、缩进与前导空格。
    第三行：前面有四个空格。
```

```unknown-lang-xyz
/* 未知语言：应当回退为纯文本显示，而不是抛出解析错误 */
function fallback(source) {
  return source.replaceAll('<', '&lt;');
}
```

### 5.8 代码块中的极端内容

```bash
# 行尾空白与不可见字符测试
printf 'hello\tworld\n'
echo "双引号、单引号'与反引号\`以及 $变量 与 ${VAR:-default}"
# 这一行故意写得很长：AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA
# 最后一行没有换行符，用于检查复制与渲染边界
last line without trailing newline
```

## 6. 引用、提示与脚注

观察多层引用 Block quotes，再从脚注回到原句。

### 6.1 基础引用

> 渲染的本质，是把一串结构化文本映射为可读、可导航、可访问的界面。**格式越丰富，越需要稳定的降级策略。**
>
> 这一段是引用块中的第二个段落，用来检查引用内部的段间距。引用中同样可以出现 `行内代码`、[链接](#6-引用提示与脚注)、*斜体* 与 ~~删除线~~。

### 6.2 嵌套引用

> 第一层引用：外层容器通常会增加左边框与浅色背景。
>
> > 第二层引用：在内层再次缩进，边框颜色可以适当变浅。
> >
> > > 第三层引用：尽量保持文字可读，不要无限叠加背景色。
> >
> > 回到第二层引用，检查边框与缩进是否归位。
>
> 回到第一层引用，段落间距应当保持一致。

### 6.3 引用中的复杂区块

> #### 引用内的小标题
>
> 引用块并不只包含纯文本，它还可以承载列表、代码与表格：
>
> 1. 第一项：检查边框是否随内容高度延伸；
> 2. 第二项：检查内部代码块是否保留独立背景；
> 3. 第三项：检查最后一段之后是否有多余留白。
>
> - 无序列表项 A
> - 无序列表项 B
>   - 嵌套项 B-1
>   - 嵌套项 B-2
>
> ```js
> // 引用中的代码块
> const quote = document.querySelector('blockquote');
> quote?.setAttribute('data-quote', 'nested');
> ```
>
> | 引用内表格 | 值 |
> | :--- | :--- |
> | 左侧边框 | 正常 |
> | 背景透明 | 正常 |

### 6.4 GitHub 风格提示块

> [!NOTE]
> 这是一条 **NOTE** 提示。适合补充背景信息、术语解释或与主线相关但不影响操作的说明。

> [!TIP]
> 这是一条 **TIP** 提示。适合给出推荐做法、快捷方式或经验性建议，例如：在深色主题下优先使用半透明边框而非纯黑阴影。

> [!IMPORTANT]
> 这是一条 **IMPORTANT** 提示。适合强调完成任务所必需的信息。若渲染器不支持该语法，它们应当优雅地退化为普通引用。

> [!WARNING]
> 这是一条 **WARNING** 提示。适合提示可能引发错误但尚未造成数据损坏的风险，例如：不要在未做净化的情况下直接渲染用户输入的 HTML。

> [!CAUTION]
> 这是一条 **CAUTION** 提示。适合提示高风险操作，例如：删除缓存前请确认当前文档已保存。

### 6.5 脚注与引用标记

脚注是长文档中常见的补充说明形式。渲染器需要为每个脚注生成唯一的编号、锚点与返回链接。除了标准脚注，部分渲染器还支持行内脚注 `^[这是行内脚注的文本，渲染后应出现在文末或弹窗中]`；如果语法不被支持，它应当原样显示，而不是吞掉后面的文字。[^footnote-render]

同一个脚注可以被多次引用：第一次引用见 [第 1 章](#1-使用说明与测试指引)[^gfm]，第二次引用出现在这里[^gfm]。理想情况下，两个上标编号应指向同一个脚注条目，并提供各自返回正文的位置。脚注编号不应破坏行高，也不应把段落行距撑开；在窄屏下，脚注内容应在文末以较小字号呈现，并保持可点击返回。

## 7. 链接、图片与媒体

比较本地图片 Local image 与缺图提示 Missing image。

### 7.1 行内链接与自动链接

- 带标题的行内链接：[RenderLab 文档中心](https://renderlab.example.com/docs "访问 RenderLab 示例文档")。
- 无标题的行内链接：[渲染规范](../../../../docs/product/interactive-previews.md)。
- 自动链接：<https://renderlab.example.com/releases/v1.0.0>。
- 邮箱链接：<docs@renderlab.example.com>。
- 页内锚点：[跳转到第 8 章](#8-数学公式与科学符号)。
- 行内代码链接：[`renderBlock()` 的实现说明](#5-代码与语法高亮)。
- 含格式的链接：[**加粗链接** 与 *斜体* `代码`](#7-链接图片与媒体)。
- 一个很长、需要折行的链接：[查看 2025 年度长文本渲染基准测试报告（包含桌面端、移动端、暗色模式、弱网与低端设备五组数据）](https://renderlab.example.com/reports/2025/long-text-rendering-benchmark?device=desktop&theme=dark&network=slow-3g&region=cn-east&format=html&include=summary%2Cdetails%2Craw-data) 。
- 裸文本链接（不应自动变成链接）：renderlab.example.com/plain-text 。

### 7.2 引用式链接

引用式链接把地址与正文分离，适合在长文档中复用：

- [GFM 规范][gfm-spec] 与 [CommonMark 规范][commonmark-spec]
- [HTML 标准][html-spec] 与 [CSS 规范][css-spec]
- 折叠式引用：[RenderLab][] 与 [Mermaid][]（大小写与空格应被规范化）
- 同一地址，不同标签：[渲染手册][RenderLab] 和 [查看其他版本][RenderLab]。

### 7.3 图片

以下两张图片在测试工作台中使用独立的工作区引用。滚到本段时观察第一张图的解码、尺寸和放大入口，再检查第二张图的失败提示。两处引用都不需要外部网络。

![渲染流程示意图](workspace://fixture/long-text-flow.svg)

**图 7-1**　从输入到输出，四个步骤应保持在同一张 640 × 160 的图内。图注跟随正文换行，放大后按 Escape 应能回到原来的阅读位置。

![缺失的流程图](workspace://fixture/missing-flow.svg)

**图 7-2**　这是预留的缺图。即使读不到图片，也应能读到这一段，不应把上一张成功的缩略图显示在这里。

### 7.4 HTML figure 与媒体说明

下面的 `html` 围栏用于阅读、选择和复制源码。在正文中检查缩进、引号和超长属性的显示。唯一的交互卡片在第 10 章。

```html
<figure>
  <img src="long-text-flow.svg" alt="渲染流程示意图" width="640" height="160">
  <figcaption>图 7-1 · 输入、解析、布局、绘制</figcaption>
</figure>
<video controls width="480" poster="long-text-flow.svg">
  <source src="demo.webm" type="video/webm">
  这里是无法播放时的替代文字。
</video>
<audio controls src="sample.mp3">这里是音频说明。</audio>
```

> [!NOTE]
> 测试工作台只提供图 7-1 的文件。普通 Markdown 阅读器未绑定该工作区时，两个引用都可能不可用。上面的媒体源码无需播放或下载资源。

## 8. 数学公式与科学符号

检查正文中的变量和独立公式 Display math 是否对齐。

### 8.1 行内公式

行内公式使用单个美元符号包裹。例如质能方程 $E = mc^2$，二次方程的求根公式 $x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$，以及欧拉恒等式 $e^{i\pi} + 1 = 0$。在句子中，$a^2 + b^2 = c^2$ 的行高应与普通文字协调，不应把整行撑得过高。更多符号：$\alpha, \beta, \gamma, \Delta, \Omega, \sum_{k=1}^{n} k$、$\int_0^\infty e^{-x^2}\,dx = \frac{\sqrt{\pi}}{2}$、$\lim_{x \to 0} \frac{\sin x}{x} = 1$。

需要显示美元符号时应当转义，例如电影票价为 \$19.99，而不是把两个美元符号之间的内容误解析为公式；同样，`$PATH` 这样的行内代码不应触发公式解析。

### 8.2 独立公式块

二次方程求根公式：

$$
x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}, \qquad a \ne 0
$$

高斯积分：

$$
\int_{-\infty}^{+\infty} e^{-x^2}\,\mathrm{d}x = \sqrt{\pi}
$$

矩阵乘法示例：

$$
\mathbf{C} = \mathbf{A}\mathbf{B} =
\begin{pmatrix}
a_{11} & a_{12} & a_{13} \\
a_{21} & a_{22} & a_{23} \\
a_{31} & a_{32} & a_{33}
\end{pmatrix}
\begin{pmatrix}
b_{11} \\
b_{21} \\
b_{31}
\end{pmatrix}
$$

分段函数与多行对齐：

$$
f(x) =
\begin{cases}
x^2, & x \ge 0 \\
-x, & x < 0
\end{cases}
\qquad\qquad
\begin{aligned}
\nabla \cdot \mathbf{E} &= \frac{\rho}{\varepsilon_0} \\
\nabla \cdot \mathbf{B} &= 0 \\
\nabla \times \mathbf{E} &= -\frac{\partial \mathbf{B}}{\partial t} \\
\nabla \times \mathbf{B} &= \mu_0\mathbf{J} + \mu_0\varepsilon_0 \frac{\partial \mathbf{E}}{\partial t}
\end{aligned}
$$

级数与连乘：

$$
\sum_{n=1}^{\infty} \frac{1}{n^2} = \frac{\pi^2}{6}, \qquad
\prod_{p\ \text{prime}} \frac{1}{1 - p^{-s}} = \zeta(s), \qquad
\binom{n}{k} = \frac{n!}{k!(n-k)!}
$$

### 8.3 公式表格

| 名称 | 表达式 | 说明 |
| :--- | :--- | :--- |
| 勾股定理 | $a^2 + b^2 = c^2$ | 直角三角形三边关系 |
| 欧拉公式 | $e^{i\theta} = \cos\theta + i\sin\theta$ | 复指数与三角函数 |
| 正态分布密度 | $f(x)=\frac{1}{\sigma\sqrt{2\pi}}e^{-\frac{(x-\mu)^2}{2\sigma^2}}$ | 参数为 $\mu$ 与 $\sigma$ |
| 泰勒展开 | $\sin x = \sum_{n=0}^{\infty}\frac{(-1)^n x^{2n+1}}{(2n+1)!}$ | 在实数域收敛 |
| 熵的定义 | $H(X) = -\sum_{x \in \mathcal{X}} p(x)\log_2 p(x)$ | 单位：比特 |

### 8.4 单位、化学式与科学计数

常见科学计数与单位：光速 $c \approx 3.00 \times 10^8\ \mathrm{m/s}$，普朗克常数 $h \approx 6.626 \times 10^{-34}\ \mathrm{J\cdot s}$，阿伏伽德罗常数 $N_A \approx 6.022 \times 10^{23}\ \mathrm{mol^{-1}}$。化学式使用 Unicode 下标：H₂O、CO₂、H₂SO₄、C₆H₁₂O₆。对照带电离子的上下标：Ca²⁺、SO₄²⁻、Fe³⁺。温度范围：−40 °C ～ 85 °C（−40 °F ～ 185 °F）。角度：30°、45°、60°、90°、180°、360°。

> [!TIP]
> 数学公式通常由 KaTeX 或 MathJax 在客户端渲染。测试时请留意公式字体加载前后是否出现明显的布局抖动（CLS），以及公式块在窄屏下是否需要横向滚动。若渲染器不支持 LaTeX，上述内容应尽量以源码形式可读地呈现。[^math]

## 9. 图表与可视化

放大流程图 Flowchart，关闭后继续阅读下一段。

### 9.1 流程图

```mermaid
flowchart TD
    A[原始文本输入] --> B{语法解析}
    B -->|成功| C[生成区块树]
    B -->|失败| D[降级为纯文本]
    C --> E[净化 HTML]
    E --> F{区块类型}
    F -->|普通文本| G[行内排版]
    F -->|表格| H[列宽计算与横向滚动]
    F -->|代码| I[语法高亮]
    F -->|公式| J[LaTeX 排版]
    F -->|图表| K[Mermaid 渲染]
    G --> L[组装虚拟列表]
    H --> L
    I --> L
    J --> L
    K --> L
    D --> L
    L --> M[浏览器绘制]
    M --> N{滚动与缩放}
    N -->|继续| L
    N -->|完成| O[上报性能指标]
    style A fill:#e7f5ff,stroke:#1971c2
    style O fill:#ebfbee,stroke:#2f9e44
```

### 9.2 时序图

```mermaid
sequenceDiagram
    autonumber
    participant U as 用户
    participant C as 客户端
    participant P as 解析服务
    participant R as 渲染器

    U->>C: 打开长文本文档
    C->>P: 请求文档内容 (id=RL-DOC-2025-001)
    P-->>C: 返回 Markdown 与元数据
    C->>R: 分块提交解析任务
    loop 每个区块
        R->>R: 解析 / 净化 / 高亮
        R-->>C: 返回渲染结果与耗时
    end
    C-->>U: 渐进式显示内容
    U->>C: 快速滚动到底部
    C->>R: 回收屏外区块并保留高度占位
    R-->>C: 完成虚拟列表更新
    C-->>U: 保持滚动位置稳定
```

### 9.3 类图与状态图

```mermaid
classDiagram
    class RenderBlock {
      +string id
      +string kind
      +string source
      +render()
    }
    class ParagraphBlock {
      +InlineNode[] children
    }
    class TableBlock {
      +Cell[][] rows
      +measureColumns()
    }
    class CodeBlock {
      +string language
      +highlight()
    }
    RenderBlock <|-- ParagraphBlock
    RenderBlock <|-- TableBlock
    RenderBlock <|-- CodeBlock
    TableBlock o-- Cell
```

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Parsing: 收到文档
    Parsing --> Rendering: 区块树就绪
    Parsing --> Fallback: 解析异常
    Rendering --> Streaming: 渐进输出
    Streaming --> Idle: 全部完成
    Rendering --> Error: 渲染超时
    Fallback --> Idle
    Error --> Idle: 用户重试
```

### 9.4 饼图与甘特图

```mermaid
pie showData
    title 渲染耗时构成（示意）
    "正文排版" : 34
    "代码高亮" : 26
    "表格测量" : 18
    "公式渲染" : 12
    "图表绘制" : 10
```

```mermaid
gantt
    title 长文本渲染测试计划（示意）
    dateFormat  YYYY-MM-DD
    axisFormat  %m-%d
    section 准备
    样本编写           :done, a1, 2025-05-01, 5d
    环境搭建           :done, a2, 2025-05-03, 3d
    section 测试
    桌面端兼容性       :active, b1, 2025-05-08, 4d
    移动端与暗色主题   :b2, after b1, 3d
    性能与内存采样     :b3, 2025-05-12, 4d
    section 收尾
    问题修复与回归     :c1, after b3, 3d
    报告归档           :c2, after c1, 2d
```

### 9.5 ASCII 图表

当渲染器不支持 Mermaid 时，纯文本图表仍然应当以等宽字体保持对齐：

```text
各章节非空白字符占比（示意）

第 1 章  使用说明      ██████▌             13.0%
第 2 章  排版样式      ██████              12.0%
第 3 章  列表层级      ████▌               9.0%
第 4 章  表格数据      ███████             14.0%
第 5 章  代码高亮      ████████▌           17.0%
第 6 章  引用脚注      ███▌                7.0%
第 7 章  链接图片      ██▌                 5.0%
第 8 章  数学公式      ███                 6.0%
第 9 章  图表可视化    ████                8.0%
第 10 章 HTML 混排     ██▌                 5.0%
第 11–14 章 附录与压测 ████▌               9.0%
```

趋势迷你图（Sparkline 字符）：▁▂▃▄▅▆▇█▇▆▅▄▃▂▁▁▂▃▅▇█▇▅▃▂▁▂▄▆█。这类字符在不同字体下的宽度可能不一致，建议使用等宽字体显示。

## 10. 富文本与 HTML 混排

把下方归档卡片与 HTML 源码示例并排对照。

### 10.1 折叠面板

下方是交互预览 Interactive preview。打开「渲染检查清单」，确认「状态对照」仍展开。用键盘折叠其中一项，再打开另一项，观察下方正文能否随预览自然移动。选择「在侧栏查看此版本」后，两处应显示同一版本，折叠状态各自独立。

```achbit-preview
artifact://artifact:long-text-preview
```

**预览后的正文**　这句话必须在卡片之外。若只看到预览源码，先检查是否在工作台的长文对话中打开了样本。普通文件阅读器不会执行这个围栏。

### 10.2 注音、缩写与上下标

卡片内的汉字带有注音，常规正文使用可直接复制的 Unicode 字符或公式。对照 H₂O、$x^2$、CO₂ 和 x² 的基线。缩写 `HTML` 和 `CSS` 在卡片内可查看完整名称。

### 10.3 定义列表

**块级元素（Block）** 是独占一行的结构单元，例如标题、段落、列表和表格。

**行内元素（Inline）** 嵌入行文中，例如 **强调**、[链接][html-spec] 和 `行内代码`。

**回退（Fallback）** 是在资源不可用时仍然提供可读的文字。例如图 7-2 下方的说明。

### 10.4 进度与度量

检查卡片内进度条和度量条对应的数值。两者分别为 **72%** 和 **86 分**。收窄预览时，文字应保持可见，且可以区分两项指标。即使不看颜色，也能从标题和数值读出区别。

### 10.5 字符实体与原始 HTML

字符实体测试：&copy; &reg; &trade; &hellip; &mdash; &ndash; &nbsp;（不间断空格）&lt;tag&gt; &amp; &quot; &apos; &#x4E2D;&#x6587;。

下面是源代码对照。这里应出现可复制的标签，不产生第二个可点击的面板。试着选中并复制包含反引号的那一行。

```html
<details>
  <summary>渲染检查清单</summary>
  <p>先确认 `正文` 完整，再检查格式。</p>
</details>
```

> 先让内容完整可读，再让内容赏心悦目。
>
> —— RenderLab 排版原则

### 10.6 安全边界提示

对话正文中的 HTML 源码仅供阅读。与第 10.1 节的交互卡片比较，下面的按钮、事件属性及失效图片都应保留在代码块中。滚过本段时不应出现按钮、弹窗或网络请求。[^security]

```html
<button type="button" data-test="example" onclick="this.textContent='changed'">仅供阅读</button>
<img src="not-requested.png" alt="源码中的图片">
```

### 10.7 多语言混排

以下是同一句话在多种语言中的写法，用于检查字体回退与行高：

- 简体中文：长文本渲染需要稳定、清晰且可访问的排版。
- 繁體中文：長文本渲染需要穩定、清晰且可存取的排版。
- 日本語：長文のレンダリングには、安定して読みやすい組版が必要です。
- 한국어: 긴 텍스트 렌더링에는 안정적이고 읽기 쉬운 조판이 필요합니다.
- English: Long-text rendering needs stable, legible, and accessible typesetting.
- Français : Le rendu de textes longs doit rester stable, lisible et accessible.
- Deutsch: Die Darstellung langer Texte muss stabil, lesbar und barrierefrei sein.
- Español: La representación de textos largos debe ser estable, legible y accesible.
- Русский: Отрисовка длинных текстов должна быть стабильной, читаемой и доступной.
- العربية: يجب أن يكون عرض النصوص الطويلة مستقرًا ومقروءًا وسهل الوصول.
- עברית: עיבוד טקסטים ארוכים צריך להיות יציב, קריא ונגיש.

## 11. 接口文档与结构化数据

在请求和响应 Request / Response 之间核对同一个字段。

本章以虚构的 RenderLab Rendering API 为例，集中展示技术文档中常见的接口说明结构：概述、认证、请求参数表、请求与响应代码块、错误码、环境变量以及速率限制提示。所有域名、路径与数据均为示例，仅用于渲染测试。

### 11.1 接口概览

| 方法与路径 | 用途 | 是否需要认证 | 典型耗时 | 幂等性 |
| :--- | :--- | :---: | ---: | :---: |
| `POST /v1/render/jobs` | 创建异步渲染任务 | 是 | 120 ms | 否 |
| `GET /v1/render/jobs/{jobId}` | 查询任务状态与结果 | 是 | 35 ms | 是 |
| `GET /v1/render/jobs/{jobId}/stream` | 订阅任务进度（SSE） | 是 | 长连接 | 是 |
| `POST /v1/preview` | 同步渲染单个区块预览 | 是 | 80–600 ms | 是 |
| `POST /v1/sanitize` | 净化 HTML 片段 | 是 | 20 ms | 是 |
| `GET /v1/themes` | 获取可用主题列表 | 否 | 25 ms | 是 |
| `GET /v1/metrics/summary` | 获取渲染性能汇总 | 是 | 180 ms | 是 |
| `DELETE /v1/render/jobs/{jobId}` | 取消并删除任务 | 是 | 45 ms | 是 |

### 11.2 认证与约定

所有需要认证的接口都在请求头中携带 Bearer Token：

```http
Authorization: Bearer <example-token>
Content-Type: application/json; charset=utf-8
Accept-Language: zh-CN
X-Request-Id: 6f2b1c1e-8a4d-4c3f-9e2a-0b7d5c8e1f23
```

- 时间字段统一使用 **ISO 8601** 格式并带时区，例如 `2025-06-18T08:30:00+08:00`。
- 分页接口使用 `limit` 与 `cursor` 参数，`limit` 的默认值为 20，最大值为 100。
- 所有响应都包含 `requestId` 字段，便于在日志中追踪链路。
- 错误响应遵循统一结构：`{ "error": { "code": "...", "message": "...", "details": [...] } }`。

### 11.3 创建异步渲染任务

`POST /v1/render/jobs`

提交一段 Markdown 文本或文档地址，创建一个异步渲染任务。任务创建后立即返回 `202 Accepted`，客户端可通过查询接口或 SSE 流获取进度。

**请求参数**

| 参数名 | 类型 | 必填 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- | :--- |
| `source` | string | 是 | — | 待渲染的 Markdown 源码，最大 2 MB |
| `format` | string | 否 | `md` | 输出格式，可选 `md`、`html`、`json` |
| `theme` | string | 否 | `auto` | 主题名称，可选 `light`、`dark`、`auto` 或自定义主题 ID |
| `priority` | integer | 否 | `5` | 优先级，范围 1–9，数值越小越优先 |
| `callbackUrl` | string | 否 | — | 任务完成后的 Webhook 回调地址，必须为 HTTPS |
| `options` | object | 否 | `{}` | 渲染选项，详见下方示例 |

**请求示例**

```bash
curl -X POST "https://api.renderlab.example.com/v1/render/jobs" \
  -H "Authorization: Bearer $RENDERLAB_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{
    "source": "# 标题\n\n正文 **加粗** 与 `代码`。",
    "format": "html",
    "theme": "auto",
    "priority": 3,
    "options": { "sanitize": true, "highlight": true, "math": true, "mermaid": false }
  }'
```

**响应示例**

```json
{
  "requestId": "6f2b1c1e-8a4d-4c3f-9e2a-0b7d5c8e1f23",
  "data": {
    "jobId": "job_01J8Z3K4M5N6P7Q8R9S0T1U2V3",
    "status": "queued",
    "format": "html",
    "theme": "auto",
    "priority": 3,
    "estimatedMs": 420,
    "createdAt": "2025-06-18T08:30:00+08:00",
    "links": {
      "self": "/v1/render/jobs/job_01J8Z3K4M5N6P7Q8R9S0T1U2V3",
      "stream": "/v1/render/jobs/job_01J8Z3K4M5N6P7Q8R9S0T1U2V3/stream"
    }
  }
}
```

- 当 `source` 超过 2 MB 时返回 `413 PAYLOAD_TOO_LARGE`，建议先上传为文档再以 `sourceUrl` 方式提交。
- `callbackUrl` 最多重试 5 次，退避间隔为 1、2、4、8、16 秒。
- 相同 `Idempotency-Key` 请求头在 24 小时内只创建一次任务。

### 11.4 查询任务状态

`GET /v1/render/jobs/{jobId}`

**路径与查询参数**

| 参数名 | 位置 | 类型 | 必填 | 说明 |
| :--- | :--- | :--- | :---: | :--- |
| `jobId` | path | string | 是 | 创建任务时返回的任务 ID |
| `include` | query | string | 否 | 逗号分隔的附加字段，可选 `blocks`、`metrics`、`warnings` |
| `wait` | query | integer | 否 | 最长等待毫秒数，范围 0–10000，用于长轮询 |

**响应示例**

```json
{
  "requestId": "a1b2c3d4-e5f6-4a7b-8c9d-0e1f2a3b4c5d",
  "data": {
    "jobId": "job_01J8Z3K4M5N6P7Q8R9S0T1U2V3",
    "status": "completed",
    "progress": 100,
    "result": {
      "html": "<h1>标题</h1><p>正文 <strong>加粗</strong> 与 <code>代码</code>。</p>",
      "stats": { "blocks": 2, "chars": 16, "renderMs": 418 }
    },
    "warnings": [],
    "finishedAt": "2025-06-18T08:30:01+08:00"
  }
}
```

任务状态取值：`queued` → `running` → `completed`；取消时为 `cancelled`；失败时为 `failed`，并在 `error` 字段中给出原因。

### 11.5 订阅任务进度（SSE）

`GET /v1/render/jobs/{jobId}/stream`

服务器发送事件（Server-Sent Events）适合观察分块渲染进度。客户端断线后应携带 `Last-Event-ID` 请求头续传。

```bash
curl -N "https://api.renderlab.example.com/v1/render/jobs/job_01J8Z3K4M5N6P7Q8R9S0T1U2V3/stream" \
  -H "Authorization: Bearer $RENDERLAB_TOKEN" \
  -H "Accept: text/event-stream" \
  -H "Last-Event-ID: 12"
```

```text
id: 13
event: progress
data: {"progress":40,"stage":"highlight","block":"code-03"}

id: 14
event: progress
data: {"progress":75,"stage":"layout","block":"table-02"}

id: 15
event: done
data: {"jobId":"job_01J8Z3K4M5N6P7Q8R9S0T1U2V3","renderMs":412}
```

- 心跳事件每 15 秒发送一次，`event: ping`，`data: {}`。
- 客户端应使用指数退避重连，并避免同时建立超过 3 条 SSE 连接。
- 当任务已结束时，服务端发送 `event: done` 后关闭连接。

### 11.6 同步预览单个区块

`POST /v1/preview`

**请求体示例**

```json
{
  "block": {
    "type": "table",
    "source": "| 列 A | 列 B |\n| :--- | ---: |\n| 1 | 2 |"
  },
  "theme": "dark",
  "sanitize": true,
  "maxChars": 4000
}
```

**响应示例**

```json
{
  "data": {
    "html": "<div class=\"rl-table-wrap\"><table>...</table></div>",
    "warnings": [{ "code": "THEME_NOT_FOUND", "message": "主题 dark-plus 不存在，已回退为 dark" }],
    "renderMs": 86
  }
}
```

单次预览最多接受 1,000 个区块或 100,000 个字符，超出时返回 `422 PREVIEW_LIMIT_EXCEEDED`。预览接口不保证与异步任务使用完全相同的高亮主题版本。

### 11.7 净化 HTML 片段

`POST /v1/sanitize`

| 参数名 | 类型 | 必填 | 默认值 | 说明 |
| :--- | :--- | :---: | :--- | :--- |
| `html` | string | 是 | — | 待净化的 HTML 片段，最大 512 KB |
| `policy` | string | 否 | `strict` | 净化策略：`strict`、`relaxed`、`custom` |
| `allowedTags` | string[] | 否 | — | 当 `policy` 为 `custom` 时生效，最多 64 项 |

```bash
curl -X POST "https://api.renderlab.example.com/v1/sanitize" \
  -H "Authorization: Bearer $RENDERLAB_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"html":"<p onclick=\"alert(1)\">hi<script>alert(2)</script></p>","policy":"strict"}'
```

```json
{
  "data": {
    "html": "<p>hi</p>",
    "removed": { "tags": 1, "attributes": 1, "protocols": 0 },
    "policy": "strict"
  }
}
```

### 11.8 主题、指标与删除任务

`GET /v1/themes?locale=zh-CN`

```json
{
  "data": [
    { "id": "light", "name": "浅色", "mode": "light", "default": true },
    { "id": "dark", "name": "深色", "mode": "dark", "default": false },
    { "id": "auto", "name": "跟随系统", "mode": "auto", "default": false },
    { "id": "solarized", "name": "Solarized", "mode": "light", "default": false }
  ],
  "meta": { "total": 4, "cacheTtl": 300 }
}
```

`GET /v1/metrics/summary?from=2025-06-01&to=2025-06-18&granularity=day`

```json
{
  "data": {
    "range": { "from": "2025-06-01", "to": "2025-06-18" },
    "totals": { "jobs": 18420, "blocks": 5624010, "errors": 37 },
    "latencyMs": { "p50": 86, "p95": 412, "p99": 980 },
    "breakdown": [
      { "kind": "paragraph", "avgMs": 2.1, "share": 0.41 },
      { "kind": "code", "avgMs": 18.4, "share": 0.22 },
      { "kind": "table", "avgMs": 12.7, "share": 0.18 },
      { "kind": "math", "avgMs": 42.0, "share": 0.11 },
      { "kind": "mermaid", "avgMs": 96.0, "share": 0.08 }
    ]
  }
}
```

`DELETE /v1/render/jobs/{jobId}`

成功时返回 `204 No Content`；任务不存在时返回 `404 JOB_NOT_FOUND`。删除操作是幂等的：重复删除同一个任务仍返回 `204`。正在运行的任务会先被取消，再删除其输出与中间状态。

### 11.9 错误码

| 错误码 | HTTP 状态 | 含义 | 客户端处理建议 |
| :--- | :---: | :--- | :--- |
| `INVALID_REQUEST` | 400 | 请求体格式错误或缺少必填字段 | 修正请求，不要自动重试 |
| `UNAUTHORIZED` | 401 | Token 缺失、过期或无效 | 刷新 Token 后重试一次 |
| `FORBIDDEN` | 403 | 无权访问该任务或主题 | 检查权限与租户归属 |
| `JOB_NOT_FOUND` | 404 | 任务不存在或已被删除 | 提示用户重新创建任务 |
| `RATE_LIMITED` | 429 | 超出速率限制 | 按 `Retry-After` 退避重试 |
| `PAYLOAD_TOO_LARGE` | 413 | 源码或 HTML 超过大小限制 | 拆分文档或改用文档地址 |
| `PREVIEW_LIMIT_EXCEEDED` | 422 | 预览区块或字符数超限 | 减少预览范围 |
| `RENDER_TIMEOUT` | 504 | 渲染超时 | 降低复杂度或稍后重试 |
| `RENDER_FAILED` | 500 | 渲染器内部错误 | 记录 `requestId` 并联系支持 |
| `THEME_NOT_FOUND` | 404 | 指定主题不存在 | 回退到 `auto` 或默认主题 |

### 11.10 环境变量

| 变量名 | 默认值 | 作用域 | 说明 |
| :--- | :--- | :--- | :--- |
| `RENDERLAB_TOKEN` | — | 客户端 | API 访问令牌，禁止提交到代码仓库 |
| `RENDERLAB_REGION` | `cn-east` | 客户端 | 服务区域：`cn-east`、`cn-north`、`ap-southeast` |
| `RENDER_MAX_CHARS` | `50000` | 服务端 | 单任务允许的最大字符数 |
| `RENDER_CONCURRENCY` | `4` | 服务端 | 每个 Worker 的并行渲染数 |
| `RENDER_CACHE_TTL` | `300` | 服务端 | 渲染结果缓存秒数 |
| `RENDER_MATH_ENGINE` | `katex` | 服务端 | 数学公式引擎：`katex` 或 `mathjax` |
| `RENDER_SANITIZE_POLICY` | `strict` | 服务端 | 全局 HTML 净化策略 |
| `RENDER_LOG_LEVEL` | `info` | 服务端 | 日志级别：`debug`、`info`、`warn`、`error` |

> [!IMPORTANT]
> 请勿在前端代码或公开仓库中暴露 `RENDERLAB_TOKEN`。本文档中的令牌字符串均为排版示例，不对应任何真实凭据。若需要在浏览器中直接调用，应通过后端签发的短期会话凭证完成。

## 12. 长文本压力测试

滚动到长日志末尾，检查 End marker 是否完整。

前面各章分别展示了不同类型的语法与结构。本章把这些格式放进更长的连续文本中，用于模拟真实阅读场景下的滚动、换行与重排压力。本章的连续长段落由程序按固定随机种子生成的“压力语料”组成：句子取自排版、布局、性能、可访问性与测试方法五个主题词库，内容彼此独立但主题相关，目的不是表达新的观点，而是补足真实长文应有的连续正文规模，使测试样本既包含丰富的格式，也保留足够的普通段落，且每次生成结果保持一致。

> [!NOTE]
> 本章的生成语料使用固定随机种子，因此每次重新生成文档时，段落顺序与文字内容保持一致。若你需要对比不同渲染器的性能，建议直接使用本文档的同一版本，而不是每次重新生成。

### 12.1 连续长段落

下面开始连续的长段落测试。每个段落长度约为二百五十到三百字，段落之间保留统一间距，每隔若干段插入一个四级标题作为停顿标记。观察重点包括：连续滚动是否流畅、文字是否被容器裁切、段落末行是否出现异常留白，以及系统字体在中英文混排时是否出现明显的基线偏移。此外，也请留意浏览器页内查找在数万字文本中的响应速度，以及滚动到底部后再回到顶部时渲染内容是否完整。

下面的段落均按自然段组织，不带列表符号，也不依赖额外的视觉装饰。段落中的加粗、斜体与行内代码只是偶尔出现，用来确认行内样式不会破坏行高或改变断行节奏。

#### 观察批次 01：连续段落

这一节的文字没有额外装饰，重点在于检验渲染器处理大量普通段落时的表现。在中文长段落中，标点符号与汉字之间的间距应当自然，行首不应出现句号、逗号或闭括号。图片应当预留与宽高比一致的占位空间，避免加载完成后把下方内容突然向下推开，造成阅读位置跳动。长任务会推迟用户输入响应，借助分片调度可以把一次大解析拆成多个可中断的小步骤。链接文字应当能够脱离上下文独立表意，避免满篇都是没有区别的“点击这里”和“了解更多”。这也提醒我们，渲染测试既要关注极端格式，也不能忽略最普通的正文段落。

这一节的文字没有额外装饰，重点在于检验渲染器处理大量普通段落时的表现。分页打印时，表格行与代码块应尽量避免被从中间截断，标题也不应孤零零地留在页尾。在移动设备上，内存占用往往比桌面更早成为瓶颈，长文档测试必须包含低端机场景。滚动容器可以加上 `tabindex="0"` 与区域标签，让键盘用户明确知道这里可以横向移动。测试样本应当同时包含正常输入、边界输入与刻意构造的异常输入，才能覆盖真实的渲染路径。这也提醒我们，渲染测试既要关注极端格式，也不能忽略最普通的正文段落。

接下来的段落继续保持相似的篇幅，以便观察连续文本在滚动过程中的布局一致性。字体子集化可以显著减小下载体积，但应保留常用标点、数字与中英文混排所需的全部字形。滚动容器可以加上 `tabindex="0"` 与区域标签，让键盘用户明确知道这里可以横向移动。记录问题时，请写明章节号、浏览器版本、窗口宽度、主题模式以及可以稳定复现的操作步骤。正文行高通常保持在一点五到一点八倍之间，过密会显得拥挤，过疏则会削弱段落的整体感。这些细节单看都很微小，但累积起来会显著影响读者对文档质量的判断。

当文档篇幅达到数万字后，段落之间的节奏与留白会直接影响整体阅读体验。代码块的横向滚动区域应当可以通过键盘访问，不能让不使用鼠标的用户无法查看长行。除了目视检查，还可以借助自动化脚本统计区块数量、溢出容器与对比度异常。中英文混排时，可以在汉字与拉丁字母之间保留轻微间距，但不应改变复制后的文本内容。当用户快速滚动时，屏外内容可以被回收，但必须保留足够的高度占位以维持滚动条稳定。只有在真实篇幅下反复验证，才能确认渲染方案在复杂文档面前依然可靠。

这一节的文字没有额外装饰，重点在于检验渲染器处理大量普通段落时的表现。窄屏测试不应只看最窄宽度，还应覆盖常见平板、分屏窗口与横竖屏切换的中间尺寸。长段落的自动换行应当避免产生过短的末行，也要防止英文单词和数字被生硬地拆开。宽表格的每一列都应有明确的最小宽度，超出容器后整体横向滚动，而不是把文字挤成竖排。对于图表密集的文档，可以延迟到区块接近视口时再初始化绘图引擎，从而减轻首屏压力。这也提醒我们，渲染测试既要关注极端格式，也不能忽略最普通的正文段落。

#### 观察批次 02：连续段落

以下内容属于压力测试语料，用来模拟真实长文中不断出现的论述段落与过渡说明。正文行高通常保持在一点五到一点八倍之间，过密会显得拥挤，过疏则会削弱段落的整体感。布局容器需要为表格、代码块与公式分别准备溢出策略，不能让单个区块撑宽整个页面。渐进式渲染让读者更早看到标题与正文，但后续区块插入时仍需防止页面发生明显跳动。滚动容器可以加上 `tabindex="0"` 与区域标签，让键盘用户明确知道这里可以横向移动。这些细节单看都很微小，但累积起来会显著影响读者对文档质量的判断。

在混合了代码、表格与公式的文档里，普通正文仍然是占比最高的内容形态。在窄屏设备上，宽表格适合放入可以横向滚动的容器，并在边缘给出渐隐提示或滚动阴影。性能采样应固定设备、浏览器版本与网络条件，至少重复三次并记录中位数与波动范围。链接文字应当能够脱离上下文独立表意，避免满篇都是没有区别的“点击这里”和“了解更多”。除了目视检查，还可以借助自动化脚本统计区块数量、溢出容器与对比度异常。把上述观察记录下来，可以为后续的样式调整与性能优化提供明确依据。

继续向下阅读，这一段用于观察长文档连续滚动时的排版稳定性与字形清晰度。虚拟列表并非银弹，对于高度不固定的区块，需要缓存测量结果并谨慎处理动态展开与收起。滚动容器可以加上 `tabindex="0"` 与区域标签，让键盘用户明确知道这里可以横向移动。当渲染器升级后，应重新运行本文档的全部检查项，并对比历史性能报告中的变化趋势。带行内代码的句子，例如使用 `text-wrap: pretty` 改善末行长度，应当保持与正文相同的行高。因此，在评估长文本渲染能力时，应当把这些基础体验纳入日常的回归检查。

这一节的文字没有额外装饰，重点在于检验渲染器处理大量普通段落时的表现。滚动容器可以加上 `tabindex="0"` 与区域标签，让键盘用户明确知道这里可以横向移动。一份好的测试报告应当区分阻断问题、体验问题与主观建议，并给出各自的优先级。在中文长段落中，标点符号与汉字之间的间距应当自然，行首不应出现句号、逗号或闭括号。层层嵌套的列表会迅速消耗横向空间，超过三级之后应考虑拆分为小标题或独立段落。这也提醒我们，渲染测试既要关注极端格式，也不能忽略最普通的正文段落。

以下内容属于压力测试语料，用来模拟真实长文中不断出现的论述段落与过渡说明。窄屏测试不应只看最窄宽度，还应覆盖常见平板、分屏窗口与横竖屏切换的中间尺寸。正文行高通常保持在一点五到一点八倍之间，过密会显得拥挤，过疏则会削弱段落的整体感。横向排列的卡片在空间不足时应换行或改为纵向排列，而不是无限压缩文字宽度与内边距。渐进式渲染让读者更早看到标题与正文，但后续区块插入时仍需防止页面发生明显跳动。把上述观察记录下来，可以为后续的样式调整与性能优化提供明确依据。

### 12.2 高密度列表与任务项

下面是一份较长的有序列表，共 18 项，每项都包含加粗关键词与行内代码。它用于检查长列表中各条目的缩进、悬挂与间距是否稳定：

1. **解析**：识别围栏代码块的起止边界，并确认语言标识被正确记录。
2. **净化**：移除事件属性与 `javascript:` 协议，只保留白名单内的标签。
3. **高亮**：对超长单行启用横向滚动，同时保留复制完整源码的能力。
4. **表格**：为 9 列宽表计算最小宽度，并在窄屏下提供独立滚动容器。
5. **公式**：确认矩阵与多行对齐公式在字体加载完成后不会发生明显抖动。
6. **图表**：在折叠面板展开后再初始化 Mermaid，避免零宽度容器导致空白。
7. **图片**：本地图片离线可用，缺图不影响后文。
8. **脚注**：同一脚注多次引用时共享条目，并提供返回正文的链接。
9. **链接**：超长 URL 在窄屏下可以折行，不把页面宽度撑出视口。
10. **目录**：点击锚点后标题不被顶部固定栏遮挡，滚动位置准确。
11. **主题**：在浅色与深色模式之间切换后，表格与代码块的配色保持协调。
12. **复制**：复制多行代码时保留缩进与换行，不夹带行号或按钮文字。
13. **查找**：页内搜索“渲染”与“RENDER-2048”时能够定位到文档各处。
14. **键盘**：仅使用 Tab、Shift+Tab 与 Esc 即可操作折叠面板与链接。
15. **打印**：分页时标题不与正文分离，表格行不被从中间截断。
16. **缩放**：页面缩放至 200% 时，正文不出现横向滚动条。
17. **长按**：移动端长按段落可以选择文本，菜单不遮挡当前行。
18. **降级**：不支持公式时显示 LaTeX 源码，不支持图表时保留可读文本。

紧随其后的是任务列表。任务项长度不一，用于观察复选框右侧文字在多行情况下的对齐方式：

- [x] 检查 H1–H6 标题的字号递减与上下间距是否一致
- [x] 检查 `**粗体**`、`*斜体*` 与 `~~删除线~~` 的叠加效果
- [x] 检查 9 列宽表在 390px 宽度下是否出现容器内横向滚动
- [ ] 检查 HTML 源码围栏只显示文字，交互只在归档预览内发生
- [ ] 检查 Mermaid 流程图在字体加载后是否重新布局
- [ ] 检查数学矩阵公式是否超出内容宽度
- [ ] 检查图片加载失败时替代文本是否完整显示
- [ ] 检查折叠面板展开后滚动锚点是否稳定

### 12.3 重复格式表格

下表使用多种行内格式填充单元格，并特意混合了中文、英文标识符与数字。请检查各列宽度是否合理、行高是否一致，以及横向滚动时表头与内容是否保持对齐：

| 编号 | 类别 | 格式片段 | 预期结果 | 标记 |
| :--- | :--- | :--- | :--- | :---: |
| P-01 | 段落 | **粗体** 与 `inline code` | 行高不增加 | 常规 |
| P-02 | 段落 | 超长 URL 折行 | 页面不横向溢出 | 重点 |
| P-03 | 标题 | H5 与 H6 连续出现 | 层级仍可区分 | 观察 |
| P-04 | 列表 | 三级嵌套混合标记 | 缩进逐级递增 | 常规 |
| P-05 | 列表 | 任务列表多行文本 | 第二行与文字对齐 | 重点 |
| P-06 | 表格 | 单元格内竖线转义 | 不误分列 | 常规 |
| P-07 | 表格 | 长单元格自然折行 | 表行高度自适应 | 观察 |
| P-08 | 代码 | 未知语言标识 | 回退为纯文本 | 重点 |
| P-09 | 代码 | 单行超过 260 字符 | 容器内横向滚动 | 重点 |
| P-10 | 引用 | 三层嵌套引用 | 边框不重叠错位 | 观察 |
| P-11 | 公式 | 3×3 矩阵 | 居中且可横向滚动 | 重点 |
| P-12 | 图表 | 时序图与甘特图 | 宽度自适应 | 观察 |
| P-13 | HTML | `details` 嵌套表格 | 展开后布局稳定 | 常规 |
| P-14 | 图片 | 工作区图片 | 离线正常显示 | 常规 |
| P-15 | 链接 | 正文与引用式链接 | 样式与普通链接一致 | 常规 |
| P-16 | 脚注 | 同一脚注多次引用 | 编号指向同一条目 | 观察 |

### 12.4 边界字符与特殊序列

最后是一组边界字符测试。它们没有实际语义，只用于确认字体回退、字素簇切分、零宽连接与符号宽度是否稳定。

- 全角字母与数字：ＡＢＣＤＥＦＧＨＩＪＫＬＭＮＯＰＱＲＳＴＵＶＷＸＹＺ　ａｂｃｄｅｆｇｈｉｊｋｌｍｎｏｐｑｒｓｔｕｖｗｘｙｚ　０１２３４５６７８９
- 带圈字符与罗马数字：①②③④⑤⑥⑦⑧⑨⑩　Ⅰ　Ⅱ　Ⅲ　Ⅳ　Ⅴ　Ⅵ　Ⅶ　Ⅷ　Ⅸ　Ⅹ
- 数学符号：∀ ∃ ∄ ∈ ∉ ∋ ∌ ⊂ ⊄ ⊆ ⊅ ∪ ∩ ∧ ∨ ¬ ⊕ ⊗ ⊥ ∥ ∠ ∟ ⊿ ∴ ∵
- 箭头与形状：→ ← ↑ ↓ ↔ ⇄ ⇒ ⇔ ▶ ◀ ▲ ▼ ◆ ◇ ○ ● □ ■ △ ▽ ※ ★ ☆
- 制表符与框线：┌ ┬ ┐ ├ ┼ ┤ └ ┴ ┘ ╔ ╦ ╗ ╠ ╬ ╣ ╚ ╩ ╝ ─ │ ━ ┃
- 表情与组合序列：🚀 🧪 🎨 📚 ✨ 🧭 🛠️ 👩‍💻 👨‍👩‍👧‍👦 🇨🇳 🏳️‍🌈 👍🏽
- 标点连写：，。、；：？！……——·～“”‘’（）【】《》〈〉「」『』
- 重音与变音符号：café naïve résumé Ångström über jalapeño São Paulo Kraków

下面是一段由不同长度行组成的文本块，用于验证等宽文本与非等宽文本的折行差异：

```text
短行
这一行稍微长一些，用来观察普通折行。
这一行包含EnglishWordsWithoutSpacesToCheckHowTheRendererBreaksLongTokensInsidePlainTextBlocks。
这一行同时包含中文、English、数字 1234567890 与符号 ∑∫√≈≠≤≥。
最后一行结束。
```

> [!TIP]
> 如果你已经滚动到这里，可以尝试回到文档顶部再快速滚动回来，检查已渲染的区块是否保持一致、图片是否仍正常显示、折叠面板状态是否被保留。这些看似简单的操作，正是长文本渲染中最容易出现回归问题的地方。

### 12.5 复制、换行与行号定位

比较两种写法的 café 和 café。后一项的重音单独编码，复制时保留组合字符。再选择 👩🏽‍💻 和 👨‍👩‍👦，检查文字选区是否意外截断。窄栏下对照普通空格 50 ms、不可断空格 50 ms 和窄不可断空格 50 ms。行内展示反引号的示例是 `` `tick` ``，相邻的普通代码 `a < b && c > d` 仍应单独着色。

下面的虚构记录用于检查等宽列、横向滚动和跨行选取。第一行和最后一行都要看见最右侧的序号。复制第 16 至 18 行，核对中间一条的动作与目标。水平滚动代码区后，代码外的标题和下一段仍然左对齐。

```text
2025-06-18T12:04:01.000Z  001  document    mount           target=chapter-01          document=render-manual  end=001
2025-06-18T12:04:02.000Z  002  heading     navigate        target=chapter-02          document=render-manual  end=002
2025-06-18T12:04:03.000Z  003  text        select          target=combining-acute     document=render-manual  end=003
2025-06-18T12:04:04.000Z  004  text        copy            target=family-emoji        document=render-manual  end=004
2025-06-18T12:04:05.000Z  005  list        indent          target=nested-list         document=render-manual  end=005
2025-06-18T12:04:06.000Z  006  list        uncheck         target=task-03             document=render-manual  end=006
2025-06-18T12:04:07.000Z  007  table       scroll-right    target=column-08           document=render-manual  end=007
2025-06-18T12:04:08.000Z  008  table       resize          target=compact-width       document=render-manual  end=008
2025-06-18T12:04:09.000Z  009  code        highlight       target=typescript          document=render-manual  end=009
2025-06-18T12:04:10.000Z  010  code        scroll-right    target=svg-attribute       document=render-manual  end=010
2025-06-18T12:04:11.000Z  011  code        copy            target=full-block          document=render-manual  end=011
2025-06-18T12:04:12.000Z  012  quote       expand          target=level-03            document=render-manual  end=012
2025-06-18T12:04:13.000Z  013  footnote    jump            target=why-50k             document=render-manual  end=013
2025-06-18T12:04:14.000Z  014  footnote    return          target=reference-01        document=render-manual  end=014
2025-06-18T12:04:15.000Z  015  link        focus           target=reference-link      document=render-manual  end=015
2025-06-18T12:04:16.000Z  016  image       decode          target=flow-svg            document=render-manual  end=016
2025-06-18T12:04:17.000Z  017  image       fallback        target=missing-flow        document=render-manual  end=017
2025-06-18T12:04:18.000Z  018  math        typeset         target=inline-sum          document=render-manual  end=018
2025-06-18T12:04:19.000Z  019  math        scroll-left     target=matrix              document=render-manual  end=019
2025-06-18T12:04:20.000Z  020  diagram     render          target=sequence            document=render-manual  end=020
2025-06-18T12:04:21.000Z  021  diagram     zoom            target=flow-chart          document=render-manual  end=021
2025-06-18T12:04:22.000Z  022  diagram     reset           target=flow-chart          document=render-manual  end=022
2025-06-18T12:04:23.000Z  023  preview     open            target=checklist           document=render-manual  end=023
2025-06-18T12:04:24.000Z  024  preview     collapse        target=states              document=render-manual  end=024
2025-06-18T12:04:25.000Z  025  preview     resize          target=side-panel          document=render-manual  end=025
2025-06-18T12:04:26.000Z  026  preview     return          target=chapter-10          document=render-manual  end=026
2025-06-18T12:04:27.000Z  027  text        wrap            target=arabic-hebrew       document=render-manual  end=027
2025-06-18T12:04:28.000Z  028  code        select          target=json-response       document=render-manual  end=028
2025-06-18T12:04:29.000Z  029  document    search          target=chapter-12          document=render-manual  end=029
2025-06-18T12:04:30.000Z  030  document    reflow          target=narrow-width        document=render-manual  end=030
2025-06-18T12:04:31.000Z  031  document    resize          target=wide-width          document=render-manual  end=031
2025-06-18T12:04:32.000Z  032  table       scroll-left     target=column-01           document=render-manual  end=032
2025-06-18T12:04:33.000Z  033  preview     expand          target=states              document=render-manual  end=033
2025-06-18T12:04:34.000Z  034  footnote    jump            target=security            document=render-manual  end=034
2025-06-18T12:04:35.000Z  035  footnote    return          target=reference-07        document=render-manual  end=035
2025-06-18T12:04:36.000Z  036  text        select          target=final-word          document=render-manual  end=036
2025-06-18T12:04:37.000Z  037  document    jump            target=last-line           document=render-manual  end=037
2025-06-18T12:04:38.000Z  038  document    restore         target=first-line          document=render-manual  end=038
2025-06-18T12:04:39.000Z  039  document    close           target=render-manual       document=render-manual  end=039
```

## 13. 常见问题

搜索错误提示 Error message，观察结果中的折行。

以下问题按“现象 → 可能原因 → 处理建议”的方式整理，既可作为测试时的排查参考，也用于补充展示问答类长文本的常见排版结构：问题使用三级标题，答案中包含段落、列表、表格、代码与引用等多种格式。

### 13.1 为什么图 7-2 不显示？

图 7-2 指向一份故意缺失的文件。请核对图 7-1 是否正常显示、第二张图有没有独立的失败反馈，以及正文能否继续往下滚动。

### 13.2 表格在窄屏上被挤压或超出容器怎么办？

常见原因是表格被直接放在普通段落容器中，既没有设置横向滚动，也没有为单元格设置最小宽度。推荐把表格包在可横向滚动的容器里：

```html
<div class="table-scroll" role="region" aria-label="可横向滚动的表格" tabindex="0">
  <table>...</table>
</div>
```

```css
.table-scroll { overflow-x: auto; max-width: 100%; }
.table-scroll table { min-width: 640px; border-collapse: collapse; }
```

这样可以保留列宽可读性，同时避免撑破页面。要注意滚动容器应能通过键盘聚焦，方便无法使用触控板的用户查看右侧内容。

### 13.3 数学公式显示为原始 LaTeX 源码是什么原因？

通常说明渲染器没有启用公式插件，或者公式字形与排版脚本加载失败。请依次检查：行内公式是否使用单个 `$` 包裹、独立公式是否使用 `$$` 包裹；公式中是否混入了不可见字符或未转义的美元符号；渲染器配置中的数学引擎（如 KaTeX 或 MathJax）是否被正确引入；内容安全策略是否阻止了数学字体的加载。如果只能降级显示，至少应保证源码中的反斜杠与花括号完整可读，而不是被 Markdown 当作转义字符吞掉。[^math]

### 13.4 复制多行代码时格式错乱或缺少换行怎么办？

优先检查复制按钮读取的是渲染后的 DOM 文本还是原始源码。若直接读取 `innerText`，行号、折叠提示与高亮节点可能被拼接进结果；更稳妥的做法是把原始代码保存在 `data-raw` 属性或独立数据表中，复制时写入纯文本。若复制到某些文档编辑器后换行丢失，可以尝试使用 `navigator.clipboard.writeText(source)`；旧环境则回退到临时 `textarea` 加 `execCommand('copy')`。行尾统一为 `\n` 可以减少跨平台差异。

### 13.5 深色主题下代码高亮与引用背景对比度不足怎么办？

深色主题并不是简单地把背景改成黑色、文字改成白色。代码高亮配色应当在这种主题下重新映射为专门的暗色主题，而不是复用浅色主题的配色；引用块与提示框的背景需要与主背景保持可辨但不过分刺眼的差异。建议用对比度工具抽查正文、注释、行号、禁用文字与链接颜色，正文对比度至少达到 **4.5:1**，大号文字至少达到 **3:1**。下表给出一个最小检查集：

| 元素 | 建议最低对比度 | 常见问题 |
| :--- | :---: | :--- |
| 正文文字 | 4.5:1 | 灰色过浅，长时间阅读疲劳 |
| 代码注释 | 3.5:1 | 与背景几乎融为一体 |
| 链接文字 | 4.5:1 | 与强调文字颜色相同，难以区分 |
| 引用边框 | 2.0:1 | 颜色过亮，抢占视觉焦点 |

### 13.6 脚注编号不连续或点击后无法返回正文怎么办？

脚注编号应由渲染器根据文档内出现顺序重新生成，而不应直接信任用户输入的数字。若发现编号重复，通常是因为脚注定义被重复插入，或同一脚注在多个位置被引用时没有建立对应关系。点击脚注上标应当滚动到文末对应条目；脚注末尾的返回箭头应能回到引用位置。若存在多次引用，至少应返回第一次引用的位置。

> 如果脚注只在弹窗中预览，也请保留键盘关闭方式（如 Esc）与焦点返回逻辑。

### 13.7 如何区分是渲染器缺陷还是内容本身的问题？

可以按下面的顺序排查：

1. **对照源码**：把同一段内容复制到最小示例中，确认是否仍然出错。
2. **替换渲染器**：在另一种 Markdown 预览工具中打开，比较结果是否一致。
3. **检查语法**：确认围栏数量成对、表格分隔行完整、HTML 标签正确闭合。
4. **观察规律**：问题是否只出现在特定格式、特定长度或特定浏览器中。
5. **记录证据**：保存源码片段、截图、控制台报错与复现步骤。

若最小示例在多个渲染器中都失败，更可能是内容语法问题；若仅在某一渲染器中失败，则应当作为该渲染器的兼容性缺陷记录。

### 13.8 长文档滚动时出现卡顿或掉帧怎么办？

先确认卡顿发生在首次打开、快速滚动还是展开折叠面板时，因为对应的原因并不相同。首次打开卡顿通常与一次性解析、高亮和公式排版有关；快速滚动卡顿常见于滚动回调中的同步测量、复杂阴影或大量节点重绘；展开折叠面板卡顿则可能来自内容重排导致的布局抖动。

```js
// 使用 requestAnimationFrame 合并滚动时的读取与写入
let ticking = false;
window.addEventListener('scroll', () => {
  if (ticking) return;
  ticking = true;
  requestAnimationFrame(() => {
    updateVisibleBlocks();
    ticking = false;
  });
}, { passive: true });
```

对于数万字的文档，还可以考虑按区块延迟渲染、缓存已测量高度，以及在长列表场景中使用虚拟滚动。性能优化的前提是稳定复现与量化指标，而不是凭感觉删减效果。

### 13.9 折叠面板里的内容无法被页内查找定位怎么办？

浏览器自带的页内查找通常不会搜索处于关闭状态的 `details` 内容，这属于预期行为。若产品要求“搜索时可以定位折叠内容”，可以在搜索前临时展开所有面板，或在应用层维护一份平铺的纯文本索引，并在命中时自动展开对应面板、滚动到匹配位置并高亮关键词。实现时需要注意：自动展开可能改变页面高度，应当先记录锚点，再在展开后恢复滚动位置，避免用户迷失在长文档中。

### 13.10 原始 HTML 被过滤、转义或原样显示怎么办？

不同渲染器对原始 HTML 的策略大致分为三类：

| 策略 | 表现 | 常见场景 |
| :--- | :--- | :--- |
| 完全过滤 | 标签与内容被移除或仅保留文本 | 安全要求高的评论系统 |
| 白名单净化 | 保留安全标签，移除事件与危险协议 | 技术文档、知识库 |
| 原样转义 | 显示为普通文本，例如 `<div>` | 纯 Markdown 只读模式 |

在 Achbit 对话中，应使用归档 HTML 和 `achbit-preview` 围栏。文件路径、普通链接和普通 `html` 围栏均有各自的用途。测试引用只在配套样本中有效，实际交付时使用本次归档返回的地址。

### 13.11 Mermaid 图表显示空白、尺寸异常或文字错位怎么办？

图表渲染失败时，先查看控制台是否有语法错误。Mermaid 对缩进、节点文本中的特殊字符（如括号、竖线、分号）比较敏感，必要时可用双引号包裹节点标签。若图表显示空白，常见原因是容器在初始化时宽度为 0，例如位于尚未展开的折叠面板内；可以在面板展开后再调用渲染，或在字体加载完成后重绘。图表尺寸异常时，请检查是否同时设置了固定的 `width` 与 `max-width`，以及 SVG 是否被全局样式强行拉伸。[^mermaid]

### 13.12 为什么不同浏览器的换行位置不完全一致？

换行结果受字体度量、可用宽度、标点避头尾规则、`word-break` 与 `overflow-wrap` 设置以及浏览器版本影响。即使文本完全相同，Windows、macOS 与移动端的默认字体不同，也可能让某个英文单词提前一行。对于普通正文，这种差异通常可以接受；如果标题或按钮对断行位置有严格要求，可以使用 `text-wrap: balance`、手动换行或为特定语言设置更合适的 `line-break` 策略，并通过多浏览器截图进行核对。

### 13.13 如何测试高 DPI 屏幕与浏览器缩放？

可以从以下几个角度进行验证：

- 在系统显示设置中切换 100%、125%、150% 与 200% 缩放，观察文字是否发虚、边框是否错位。
- 在浏览器中调整页面缩放（`Ctrl/Cmd` 加 `+` / `-`），检查布局是否仍然稳定。
- 在移动设备模拟器中设置不同的 `devicePixelRatio`，确认 1px 边框与图标不会消失。
- 检查图片的 `srcset` 与 `sizes` 是否正确选择了合适分辨率的资源。
- 对代码块与表格分别在 200% 缩放下截图，确认没有内容被裁剪。

高 DPI 环境下最容易暴露的问题是细线消失、背景图模糊与小字号不可读，建议至少覆盖一种桌面高分屏和一种移动高分屏。

### 13.14 提交渲染问题时应该附带哪些信息？

一份便于定位问题的报告通常包含以下字段：

```yaml
title: "宽表格在移动端撑破页面"
chapter: "4.3 宽表格与单元格内换行"
browser: "Safari 17.5 / macOS 14.5"
viewport: "390x844 / DPR 3 / 页面缩放 100%"
theme: "dark"
repro:
  - "打开第 4.3 节"
  - "横向滚动页面"
expected: "表格在自身容器内横向滚动，页面宽度不变"
actual: "整页可以左右拖动，右侧出现大片空白"
attachments:
  - screenshot.png
  - console.log
  - minimal-example.md
```

正文中请尽量给出**最小复现片段**，而不仅是整页截图。如果问题与性能相关，还可以补充 Performance 面板录制的 trace 文件与大致的内存占用。

## 14. 附录

核对术语表 Glossary 中同一行的中文、英文和解释。

### 14.1 术语表

下表列出本文档使用的主要术语及其中英文对照，共 45 条，可作为表格长内容与中英文混排的补充测试样本。

| 序号 | 术语 | 英文 | 定义 | 关联章节 |
| ---: | :--- | :--- | :--- | :--- |
| 1 | **渲染管线** | Rendering Pipeline | 把原始文本依次经过解析、净化、布局与绘制，最终转换为界面的完整处理流程。 | 第 1、9 章 |
| 2 | **抽象语法树** | AST | 用树状结构表示文档语法层级的中间结果，便于遍历、转换与渲染。 | 第 5、9 章 |
| 3 | **块级元素** | Block Element | 独占一行的结构单元，例如标题、段落、列表、表格与代码块。 | 第 10 章 |
| 4 | **行内元素** | Inline Element | 嵌入行文中的结构单元，例如强调、链接、行内代码与上下标。 | 第 2、10 章 |
| 5 | **围栏代码块** | Fenced Code Block | 使用三个反引号或波浪线包裹的代码区域，可附带语言标识。 | 第 5 章 |
| 6 | **语法高亮** | Syntax Highlighting | 按编程语言词法规则为代码着色的过程，无法识别时应回退为纯文本。 | 第 5 章 |
| 7 | **虚拟列表** | Virtual List | 只渲染视口附近区块的列表技术，用高度占位维持滚动条稳定。 | 第 4、12 章 |
| 8 | **首次内容绘制** | FCP | 浏览器首次绘制出任何文本或图像内容的时间点，是首屏体验的基线指标。 | 第 4 章 |
| 9 | **最大内容绘制** | LCP | 视口内最大内容元素完成绘制的时间点，用于衡量主要内容可见速度。 | 第 4、13 章 |
| 10 | **累计布局偏移** | CLS | 页面元素在加载过程中发生意外位置移动的累计分数，越小越稳定。 | 第 8、13 章 |
| 11 | **软换行** | Soft Wrap | 由容器宽度和断行规则自动产生的换行，不改变文本的实际内容。 | 第 2、13 章 |
| 12 | **硬换行** | Hard Break | 通过行尾空格、`<br>` 或反斜杠显式指定的强制换行。 | 第 2 章 |
| 13 | **零宽空格** | Zero-width Space | 不占可见宽度的断行提示字符，过度使用会影响复制与搜索。 | 第 2 章 |
| 14 | **标点悬挂** | Hanging Punctuation | 让行首或行尾标点略微超出内容边界的排版手法，用于保持文字边缘整齐。 | 第 2 章 |
| 15 | **行高** | Line Height | 同一段落中相邻文本行基线之间的距离，常用倍数值表示。 | 第 1、2 章 |
| 16 | **字重** | Font Weight | 字体的粗细程度，常见取值从 100 到 900；强调不应只依赖字重变化。 | 第 2 章 |
| 17 | **字体回退** | Font Fallback | 当前字体缺少某个字形时，按字体栈顺序寻找替代字体的机制。 | 第 10 章 |
| 18 | **对比度** | Contrast Ratio | 前景色与背景色之间的亮度比值，用于评估文字可读性。 | 第 10、13 章 |
| 19 | **暗色主题** | Dark Theme | 以深色背景为主的界面配色方案，代码高亮需使用配套的暗色配色。 | 第 1、13 章 |
| 20 | **净化** | Sanitization | 移除不可信 HTML 中的危险标签、属性与协议，防止脚本注入。 | 第 10、11 章 |
| 21 | **白名单** | Allowlist | 仅允许明确列出的标签、属性或协议通过的过滤策略，比黑名单更安全。 | 第 10、13 章 |
| 22 | **跨站脚本** | XSS | 通过注入恶意脚本窃取数据或干扰页面的攻击方式，常见于未净化的 HTML。 | 第 10 章 |
| 23 | **脚注** | Footnote | 对正文某处进行补充说明的注释，通常以上标编号并汇总在文末。 | 第 6 章 |
| 24 | **引用块** | Blockquote | 用于表示摘录、引用或提示的缩进区块，可嵌套并容纳其他块级内容。 | 第 6 章 |
| 25 | **提示框** | Admonition | 带语义标签的强调区块，如 NOTE、TIP、WARNING 与 CAUTION。 | 第 6 章 |
| 26 | **折叠面板** | Disclosure | 通过 `details` 与 `summary` 实现的展开收起组件，用于隐藏次要内容。 | 第 10、13 章 |
| 27 | **注音** | Ruby Annotation | 在汉字或日文上方标注读音的排版方式，由 `ruby`、`rt` 与 `rp` 标签实现。 | 第 10 章 |
| 28 | **数学排版** | Math Typesetting | 把 LaTeX 公式转换为高质量数学字形的过程，常见引擎有 KaTeX 与 MathJax。 | 第 8 章 |
| 29 | **服务端渲染** | SSR | 在服务器端生成 HTML 后再发送给浏览器的渲染方式，有利于首屏与 SEO。 | 第 11 章 |
| 30 | **渐进式渲染** | Progressive Rendering | 先输出已完成的部分内容，再逐步补充后续区块的渲染策略。 | 第 1、11 章 |
| 31 | **增量渲染** | Incremental Rendering | 把大文档拆分为小批次更新，避免一次性占用主线程过长时间。 | 第 9、11 章 |
| 32 | **长任务** | Long Task | 在主线程上连续执行超过约 50 毫秒的任务，会推迟用户输入与动画响应。 | 第 12、13 章 |
| 33 | **滚动锚定** | Scroll Anchoring | 内容高度变化时自动调整滚动位置，保持用户当前阅读的锚点不跳动。 | 第 10、13 章 |
| 34 | **横向滚动容器** | Horizontal Scroll Container | 为宽表格或长代码行提供独立滚动条的包装容器。 | 第 4、5 章 |
| 35 | **表格布局** | Table Layout | 决定表格列宽、单元格换行与溢出行为的一系列排版规则。 | 第 4 章 |
| 36 | **列宽测量** | Column Measurement | 根据内容、最小宽度与容器宽度计算表格各列尺寸的过程。 | 第 4、9 章 |
| 37 | **响应式图片** | Responsive Image | 根据视口大小与像素密度选择合适图片资源的机制，常用 `srcset` 与 `sizes`。 | 第 7、13 章 |
| 38 | **替代文本** | Alt Text | 图片无法显示或供屏幕阅读器朗读时使用的文字描述。 | 第 7、10 章 |
| 39 | **可访问性树** | Accessibility Tree | 浏览器提供给辅助技术使用的语义树，由 DOM 与无障碍属性共同生成。 | 第 10 章 |
| 40 | **幂等性** | Idempotency | 同一请求执行一次或多次产生相同结果的性质，常用于重试与删除接口。 | 第 11 章 |
| 41 | **速率限制** | Rate Limiting | 限制单位时间内请求次数的保护机制，超限时通常返回 429 与重试时间。 | 第 11 章 |
| 42 | **服务端事件** | Server-Sent Events | 基于 HTTP 的单向事件流，适合推送渲染进度与状态更新。 | 第 11 章 |
| 43 | **长轮询** | Long Polling | 客户端发起请求后由服务端保持连接直到有结果或超时的轮询方式。 | 第 11 章 |
| 44 | **设计令牌** | Design Token | 以命名变量保存颜色、间距、字号等设计决策，便于主题切换与统一维护。 | 第 4、10 章 |
| 45 | **降级策略** | Graceful Degradation | 当目标能力不可用时，退而提供仍可阅读、可操作的基础实现。 | 第 1、5、9 章 |

### 14.2 版本记录

| 版本 | 日期 | 类型 | 主要变更 | 维护人 |
| :--- | :--- | :--- | :--- | :--- |
| `1.0.0` | 2025-06-18 | 正式版 | 补齐第 11–14 章与压力测试语料，整体规模调整至约 5 万字。 | 文档组 |
| `0.9.2` | 2025-06-10 | 修订 | 新增 Mermaid 甘特图与状态图；修正脚注重复引用时的编号问题。 | 陆行舟 |
| `0.9.1` | 2025-06-04 | 修订 | 扩展宽表格至 9 列；补充移动端横向滚动与表头吸顶说明。 | 陈屿 |
| `0.9.0` | 2025-05-28 | 预览版 | 新增长文本压力测试章节、性能采样表与浏览器兼容性矩阵。 | 白露 |
| `0.8.3` | 2025-05-20 | 修订 | 完善数学公式章节，增加矩阵、分段函数与麦克斯韦方程组示例。 | 沈青 |
| `0.8.2` | 2025-05-14 | 修订 | 补充 HTML 白名单与 XSS 安全边界测试，加入 `details` 嵌套示例。 | 顾南 |
| `0.8.1` | 2025-05-09 | 修订 | 增加代码块内超长单行、未知语言回退与 Diff 高亮示例。 | 许嘉木 |
| `0.8.0` | 2025-05-05 | 预览版 | 完成前 10 章初稿，建立排版、列表、表格、引用与媒体测试样本。 | 林知远 |
| `0.7.0` | 2025-04-28 | 草案 | 确立章节结构与格式清单，确定脚注、提示框与目录的统一写法。 | 周予安 |

### 14.3 参考资料

1. [CommonMark 规范](https://spec.commonmark.org/)：Markdown 语法的社区标准，适合对照块级与行内解析规则。
2. [GitHub Flavored Markdown 规范](https://github.github.com/gfm/)：在 CommonMark 基础上扩展表格、任务列表、删除线与自动链接。
3. [MDN Web Docs — HTML](https://developer.mozilla.org/zh-CN/docs/Web/HTML)：查询元素语义、属性与浏览器兼容性。
4. [W3C Web Content Accessibility Guidelines](https://www.w3.org/WAI/standards-guidelines/wcag/)：无障碍对比度、键盘操作与语义结构要求。
5. [KaTeX 官方文档](https://katex.org/docs/supported.html)：支持的 LaTeX 命令与渲染选项。
6. [Mermaid 官方文档](https://mermaid.js.org/intro/)：流程图、时序图、类图与甘特图语法。
7. [WHATWG HTML Standard](https://html.spec.whatwg.org/)：HTML 解析、表格模型与表单元素的权威规范。
8. RenderLab 内部规范（虚构）：《长文本渲染验收清单》《暗色主题设计令牌》《前端安全净化指引》。

### 14.4 脚注定义

[^why-50k]: 把规模定在约五万个非空白字符，是因为这一长度足以暴露首屏渲染、虚拟列表、滚动性能与内存占用方面的差异，同时又能在常规设备上于数秒内完成加载，便于反复测试。

[^gfm]: GitHub Flavored Markdown 在 CommonMark 基础上增加了表格、任务列表、删除线、自动链接与脚注等扩展。不同渲染器对扩展语法的支持程度不同，因此本文档同时保留了标准语法与扩展语法两类样本。

[^footnote-render]: 脚注条目一般集中显示在文末。部分渲染器会把多个脚注合并为可折叠区域，另一些则只显示编号而不提供返回链接。

[^math]: 数学公式由客户端排版引擎渲染。若引擎脚本或字体加载失败，建议降级显示原始 LaTeX 源码，而不是显示空白或报错占位。

[^security]: 净化策略应当默认拒绝危险标签与事件属性，只保留明确允许的白名单；仅依赖正则表达式删除 `<script>` 不足以防御复杂的脚本注入。

[^mermaid]: Mermaid 在初始化时需要容器具有可测量的宽度。位于隐藏容器（例如未展开的折叠面板）中的图表，应在容器可见后再执行渲染。

[^a11y]: 可访问性并不是附加功能，而是渲染质量的一部分。标题层级、替代文本、键盘焦点与颜色对比度都应当纳入长文本渲染的验收范围。

[gfm-spec]: https://github.github.com/gfm/ "GitHub Flavored Markdown 规范"
[commonmark-spec]: https://spec.commonmark.org/ "CommonMark 规范"
[html-spec]: https://html.spec.whatwg.org/ "HTML 标准"
[css-spec]: https://www.w3.org/Style/CSS/ "CSS 规范"
[RenderLab]: https://renderlab.example.com/ "RenderLab 示例站点"
[Mermaid]: https://mermaid.js.org/ "Mermaid 文档"

### 14.5 结语

《长文本渲染测试手册》到这里就结束了。回归记录 Regression notes 请写明窗口宽度、主题和对应章节。本文档刻意把标题、强调、列表、表格、代码、引用、脚注、链接、图片、公式、图表、HTML 混排、接口文档、问答与压力测试语料放在同一篇长文中，希望它能帮助你在真实规模下观察渲染器的表现，而不仅仅是在几十行的小例子里验证语法。可访问性与性能同样属于渲染质量的一部分，值得在每一轮回归中被认真检查。[^a11y]

**— 全文完 —**
