# 文档模块集成与 Quiet.md 同步指南

## 状态

Quiet.md 编辑能力已经接入 GetNotic。文档作为 `getnotic-rs/` 内部模块运行，拥有独立的代码 crate 和文档库；GetNotic 继续负责应用窗口、侧栏导航、主题、语言和应用生命周期。

后续 Quiet.md 发布编辑器或文档核心更新时，可以把相关变更同步到 GetNotic。同步采用**选择性移植**：复用对应的上游功能改动，同时保留 GetNotic 的 GPUI 版本、应用外壳、主题/国际化接法和本地数据边界。不要把 Quiet.md 整个应用目录覆盖进来。

## 当前架构

```text
getnotic-app
├── src/shell.rs                         Section 与侧栏导航
├── src/pages/documents.rs              GetNotic 页面、列表、保存和应用动作
└── src/ui/list_table.rs                 我的笔记与我的文档共用的列表组件

getnotic-document-core                   MIT；无 GPUI
├── model / docxml / editor              文档模型、DocxXML、编辑操作与撤销
├── store                                文档索引、附件、回收站和恢复
└── paste / markdown / emoji / lang      导入导出与文档数据

getnotic-document-editor                 MIT；GetNotic 的 GPUI 适配层
├── editor                               编辑器视图和交互
├── theme / themes / editor_theme        编辑器主题适配
├── clipboard / input / shortcuts       输入、剪贴板和快捷键
└── assets                               编辑器图标、字体和主题资源
```

crate 在 workspace 根 `Cargo.toml` 中声明为 `getnotic-document-core` 和 `getnotic-document-editor`。应用侧文档入口通过 `pages::documents::DocumentsPage` 接入，不依赖会议页面模型。

### 数据与依赖边界

- `getnotic-document-core` 不依赖 GPUI；文档模型和编辑内核应保持可独立测试。
- `getnotic-document-editor` 使用 GetNotic workspace 锁定的 `gpui-kit = 0.7.3` 与 `gpui-pre = 0.3.9`。Quiet.md 的 GPUI/Taffy 补丁不能带入此 crate。
- 文档库存储在 `~/Documents/Quiet.md`；`QUIET_MD_HOME` 可为测试或显式运行指定独立目录。文档文件、索引、图片、附件和回收站不会进入会议库。
- `DocumentsPage` 负责 GetNotic 的页面导航、保存/退出保护、列表操作和主题接合；通用编辑功能留在文档 crates。
- 用户选择左侧“我的文档”时从编辑器回到列表。编辑器中不额外放返回按钮。
- `README.md` 的 crates 概览应列出两个文档 crate；功能和维护细节以本文为准。

## Quiet.md 上游与代码对应关系

上游仓库：[s1dashu/quiet-md](https://github.com/s1dashu/quiet-md)。本机开发检出通常位于 `/Users/chinaxxren/Desktop/Voice/quiet-md`，远程检出或其他开发环境应使用 GitHub 仓库地址，不依赖该绝对路径构建。

| Quiet.md 上游 | GetNotic | 同步说明 |
|---|---|---|
| `crates/core/src/model.rs`、`docxml.rs`、`editor/`、`store.rs`、`paste.rs`、`markdown.rs` 等 | `crates/getnotic-document-core/src/` | 核心逻辑优先同步；保留 GetNotic crate 名、依赖边界和 GetNotic 已有适配。 |
| `src/editor/**` | `crates/getnotic-document-editor/src/editor/**` | 逐功能同步；处理 GPUI API、快捷键、主题和应用状态差异。 |
| `src/clipboard.rs`、`input.rs`、`highlight.rs`、`editor_theme.rs`、`feishu_theme.rs`、`theme.rs`、`themes.rs`、`transfer.rs`、`ui.rs` 等 | `crates/getnotic-document-editor/src/` 对应模块 | 对照文件职责移植；GetNotic 的窗口与全局设置接入留在适配层。 |
| `assets/editor-icons/`、`assets/fonts/`、`assets/themes/` | `crates/getnotic-document-editor/assets/` | 仅同步编辑器实际使用且许可允许分发的资源，并检查构建脚本和资产清单。 |
| `src/app.rs`、`home.rs`、`sidebar.rs`、`main.rs`、更新器等独立应用外壳 | 不直接复制 | GetNotic 已有 shell、列表、导航和应用生命周期继续作为宿主。将有用的独立编辑能力拆出后移植。 |

以上是职责映射，不代表文件可逐个覆盖。两个仓库有不同的 GPUI 版本、依赖名、国际化、图标和主题接口；代码变更应按功能追踪并保留两侧适配。

## 后续同步流程

1. **固定上游基线。** 在 Quiet.md 仓库读取当前分支和提交，例如 `git rev-parse HEAD`；记录本次比较的起止提交，避免以浮动的 `main` 或未经核对的发布版本作为依据。
2. **筛选相关变更。** 查看 `git log <上次同步提交>..<本次目标提交> -- crates/core/src src/editor assets` 与对应 diff。排除独立窗口、启动流程、应用设置、主页/侧栏和更新器，除非其中含有可独立移植的编辑功能。
3. **按功能移植，不整目录替换。** 核心模型、DocxXML、编辑内核、存储格式的更新先落在 `getnotic-document-core`；视图/快捷键/菜单/渲染更新落在 `getnotic-document-editor`；必要的宿主动作才改 `getnotic-app`。为该次变更记录上游提交号和受影响文件。
4. **处理接口差异。** 保持 `gpui-kit`/`gpui-pre` 锁定版本。遇到上游新 GPUI API 时，改写适配到当前 API；不要为同步功能顺手升级 GPUI、GPUI Kit、Taffy 或替换 GetNotic 的应用主题和国际化。
5. **检查格式和资源兼容。** DocxXML、存储索引及既有附件路径要保持可读写；新格式字段需有默认值/版本策略。字体、图标和主题资源同步时检查其许可证及 `build.rs` 资产收集规则。不要把 Quiet.md 的商业图标或品牌资产带入 GetNotic。
6. **验证后记录。** 运行下面的检查；在本文“同步记录”追加上游起止提交、移植范围、保留/改写的差异和验证结果。即使某次没有同步，也可记录检查的上游提交，避免重复审查。

没有必要为每次上游提交同步全部改动。只同步编辑器和文档核心相关、能够适配且不会改变 GetNotic 数据边界的功能。若上游改动要求修改 GetNotic 的 GPUI 依赖、迁移用户文档库、改变存储格式兼容策略或改变应用外部行为，应先列明影响再确定处理方式。

## 修改规范

- 结构性文档操作通过 `getnotic-document-core` 的 `editor::Core`；按 Quiet.md 的既有顺序执行 checkpoint、core 操作、changed 通知。新增结构操作时同步扩展随机编辑测试。
- DocxXML 读写保持稳定；修改解析/序列化时验证所有 block fixture 往返。未知结构应按核心当前语义保留，不能因同步而静默丢弃用户内容。
- 编辑器界面改动留在 `getnotic-document-editor`；应用路由、文档列表和保存生命周期留在 `getnotic-app`。跨层调用只加实现需要的窄接口。
- 文档存储测试只使用临时目录。不得用测试或同步步骤修改真实的 `~/Documents/Quiet.md` 数据。
- Quiet.md 上游仓库要求不运行 rustfmt；同步时不要在上游检出中运行格式化器。GetNotic 仓库的格式检查只针对 GetNotic 中的改动，并遵循 GetNotic 自己的项目约定。

## 验证

在 `getnotic-rs/` 运行：

```sh
cargo test -p getnotic-document-core -p getnotic-document-editor
cargo check -p getnotic-app
```

涉及文档核心变更时，还应验证 DocxXML round-trip、撤销/重做和 `random_edits`；新增编辑操作时按 Quiet.md 的约定用多个随机种子运行 fuzzer。涉及渲染、输入、剪贴板或主题时，在 macOS 与至少一个非 macOS 平台验证编译，并做对应界面检查。测试使用临时目录，不连接或清理用户文档库。

## 完成情况

- `我的文档` 已作为 GetNotic 主窗口中的独立工作区接入。
- 文档列表、编辑器、导入/导出、删除/恢复和独立存储已接入；文档列表复用“我的笔记”的表格布局和操作菜单组件。
- 编辑器支持 GetNotic 主题与中英文界面；后续上游编辑器功能按本指南选择性同步。

## 同步记录

| 日期 | Quiet.md 上游提交 | GetNotic 同步提交/变更 | 说明 |
|---|---|---|---|
| 2026-11-08 | `b9bed5513a222292d92601c50bbd4e6850882dea` 为本次架构核对基线；不作为已接入代码的精确来源提交 | 首次建立维护说明 | 已核对 Quiet.md 的 core/editor 分层及 GetNotic 文档 crate；导入代码的精确来源提交尚未登记。 |
| 2026-12-09 | `e2a9a5f555166bb2915b99cb1643d6d89affd1fc` | 工作区修改 | 未调整过的表格按正文栏宽度等分填充。拖动列宽时保存其他列当前显示的宽度，并保留窄窗口下的横向滚动。 |
