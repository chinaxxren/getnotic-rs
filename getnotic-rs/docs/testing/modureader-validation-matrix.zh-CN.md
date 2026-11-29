# ModuReader 借鉴项：验证矩阵

检查日期：2026-11-29

本文区分 CI 配置、当前本地测试和人工验收；**CI 中存在某项检查不等于本次变更已在该平台通过**。构建、测试、实机验收、安装和发布分别记录，不互相替代。

## 本次工作区验证

| 范围 | 验证 | 结果 | 未覆盖 |
|---|---|---|---|
| 浏览器扩展 | `node --test getnotic-rs/browser-capture/capture.test.mjs` | 4 项通过 | 未在 Chrome/Edge 实际加载扩展；未真实登录抓取 |
| Cookie 凭据与错误分类 | `cargo test -p getnotic-engine link_download --locked` | 27 项通过、3 项忽略 | 系统凭据库及浏览器 Cookie UI 的端到端验收 |
| AI 错误分类与安全诊断 | `cargo test -p getnotic-ai error::tests --locked` | 1 项通过 | 此项历史记录保留，扩展日志审查按用户要求停止 |
| AI crate 回归 | `cargo test -p getnotic-ai --lib --locked` | 175 项通过 | 应用日志脱敏审查不再列为待办 |
| 离线 GGUF 模型导入 | `cargo test -p getnotic-ai catalog::tests::local_import_requires_a_pinned_model_and_installs_atomically --locked` | 1 项通过 | UI 验证跟随设置模型测试；仅覆盖目录中的 GGUF 模型 |
| 离线语音模型文件导入 | `cargo test -p getnotic-speech models::tests --offline` | 5 项通过 | fixture 覆盖固定文件、直接模型文件和完整多文件匹配；未实机导入大体积模型 |
| 离线 llama.cpp 运行时归档 | `cargo test -p getnotic-ai runtime::tests::runtime_archive_import_stages_only_the_pinned_archive --locked` | 1 项通过 | fixture 覆盖归档校验与暂存；未实机验证真实平台归档 |
| 设置模型与资源存储 | `cargo test -p getnotic-app pages::settings::models --locked` | 6 项通过 | 未做桌面文件选择器和存储统计刷新按钮的人工交互验收 |
| 资料库空间统计与更新缓存清理 | `cargo test --locked -p getnotic-app -p getnotic-update -p getnotic-i18n` | 181 项通过、4 项忽略 | 验证更新缓存计入总量、清理后重新统计、跳过符号链接并保留外部笔记。桌面确认弹窗和 Windows/Linux 实机更新仍待验收 |
| 设置导入校验 | `cargo test -p getnotic-core settings::tests::settings_import --locked` | 2 项通过 | GPUI 文件选择/确认界面编译通过，未做桌面人工交互验收 |
| Ask/会议索引日志迁移 | `cargo test -p getnotic-app ask --locked`、`cargo test -p getnotic-engine pipeline --locked` | 分别 12 项和 5 项通过 | 未对应用中所有原始错误日志做完审计 |
| 网络笔记/下载 | `cargo test -p getnotic-app link_download --locked` | 29 项通过、4 项忽略 | 被忽略的模型/真实网页场景、浏览器 UI 和真实登录站点 |
| 补丁格式 | `git diff --check` | 通过 | 不代表编译或运行通过 |

`cargo clippy -p getnotic-ai --lib --locked -- -D warnings` 未通过，当前 crate 还有 9 项 lint，分布在未由本次离线导入修改的 `getnotic_transcript.rs`、`getnotic_realtime.rs`、`getnotic_summary.rs`、`plans/codex.rs` 和 `think.rs`。本次变更涉及的模型导入代码已通过测试与 rustfmt。

`cargo clippy -p getnotic-speech --all-targets --offline -- -D warnings` 也被 `getnotic-audio/src/recorder.rs` 的 3 项既有 lint 阻挡，未报告语音模型导入代码相关 lint。

以上 Rust 测试在当前 macOS 工作区运行。没有因此声称本次改动已在 Linux 或 Windows 构建、安装或发布。

## 平台能力与自动化边界

| 平台 | 仓库已有自动化 | 本次登录抓取验收 | 硬件/系统权限 |
|---|---|---|---|
| macOS (Apple Silicon / Intel) | Release workflow 对两种架构打包；本次在 macOS 运行了上表定向 Rust 测试 | 未做真实 Chrome/Edge 登录页验收 | Metal/内存压力、系统凭据库、麦克风/屏幕权限需相应设备单独验证 |
| Linux x86-64 | Linux & Windows workflow 配有格式、Clippy、workspace tests、release build/package 和桌面截图检查 | 未做真实浏览器登录页验收 | 桌面环境、音频后端、Vulkan/GPU 驱动依机器而异 |
| Windows x86-64 | Linux & Windows workflow 配有 workspace tests、release build/package；GitHub-hosted runner 另运行桌面检查 | 未做真实浏览器登录页验收 | WASAPI、GPU 驱动、凭据管理器和权限行为需 Windows 实机验证 |

平台表只记录仓库当前配置和已明确的限制，不表示每次 CI 都已运行，也不表示所有设备组合受支持。工作流定义见仓库根目录 `.github/workflows/linux-windows.yml` 与 `release.yml`。

## 登录网页抓取的人工验收清单

每个平台至少使用 Chrome 或 Edge，逐项记录浏览器版本、应用版本、站点和结果；Cookie 值、完整 URL 查询参数和文章正文不得写入验收记录。

1. 登录一个确实要求登录的网页，点击扩展：不应出现扩展主动发起的逐站点 Cookie 授权弹框；任务应到达桌面端。
2. 检查桌面端能用当前站点 Cookie 抓取正文与图片，并且只在成功后创建笔记。
3. 退出登录或移除该站点已保存 Cookie 后重试：不得把匿名失败显示为成功，也不得创建空笔记。
4. 检查日志、任务历史和 Markdown：没有 Cookie 值、Authorization、完整带凭据 URL 或网页原始 HTML。
5. 确认扩展不会提交 HTML/正文/图片；这些内容仍由桌面端抓取和保存。

当前状态：上述真实浏览器人工清单**尚未完成**。自动化测试不能替代它。
