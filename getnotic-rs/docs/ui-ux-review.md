# GPUI 界面与性能优化评估

## 结论

现有 GPUI 界面已经大量使用 `flex`、`size_full()`、滚动容器和 GPUI Kit；会议记录列表与会议转录也已有虚拟列表。优化重点应放在少数有源码证据的边界问题，而不是把所有像素值替换掉、把所有 Flex 改成 Grid，或再拆一轮组件。

本报告是静态源码评估，按潜在用户影响排序。未运行桌面应用、辅助技术或性能基准，需按“验证后实施”理解性能与键盘交互建议。

## 优先处理

### P1：窗口尺寸下限与屏幕缩放约束互相冲突

主窗口先将初始尺寸限制到主显示器的 92%，随后又要求最小窗口为 960×640。对较小的可用桌面区域，最小值可能大于前一步算出的窗口尺寸，导致窗口无法完整适配或被窗口管理器强行放大。

- 证据：[main.rs](../crates/getnotic-app/src/main.rs#L327)（初始尺寸计算与 92% 限制）及 [main.rs](../crates/getnotic-app/src/main.rs#L340)（最小尺寸）。
- 建议：明确产品支持的最小工作区，并让初始尺寸、最小尺寸及主要页面布局采用同一约束；小于该工作区时，优先收缩次要面板或切换为单栏，而不是让内容横向挤压。
- 验证：在小分辨率、系统缩放和窗口平铺场景检查所有页面的主操作、设置分类、Ask 历史栏及对话框是否仍可到达；确认窗口初始尺寸不会违反最小尺寸。

### P1：实时转录会随录音时长持续重建全部字幕行

实时页在渲染时复制完整 `live_preview.lines`，再为每一行构造元素；列表没有虚拟化。录音达到数百或数千段后，单次更新的复制和布局成本会随历史长度增长。

- 证据：[live_transcription.rs](../crates/getnotic-app/src/pages/live_transcription.rs#L384)（复制行数据）及 [live_transcription.rs](../crates/getnotic-app/src/pages/live_transcription.rs#L435)（完整渲染滚动列表）。
- 建议：先用长录音确认帧耗时和内存曲线；若随行数明显退化，将可见行交给虚拟列表，同时保留完整转录、搜索和跳转语义。不要通过裁掉旧行来降低渲染量，以免丢失用户仍需查看的内容。
- 现有可复用模式：[meetings/list.rs](../crates/getnotic-app/src/pages/meetings/list.rs#L294) 使用 `list` 与 `ListState`；[meetings/mod.rs](../crates/getnotic-app/src/pages/meetings/mod.rs#L498) 管理转录行的虚拟列表状态。确认固定/动态行高在当前 GPUI Kit 版本中的支持方式后再选用。
- 验证：用持续录音或可重复的长字幕数据测 100、1,000、5,000 行时的滚动帧率、输入延迟和内存；检查自动跟随最新行、手动向上滚动、暂停及完整转录保存没有回归。

### P1：关键自定义点击区偏小，焦点反馈需要实机确认

侧栏导航行高为 32px；共享图标按钮是 14px 图标加 6px 内边距，整体约 26px；会议历史分页格为 28×28px。实时录音按钮高度为 28px。鼠标环境未必需要统一 44px，但小目标对高频操作、触屏及精细指针操作不友好。侧栏行和部分自定义 `div` 使用点击回调，源码中没有明显的按下态或焦点态样式。

- 证据：[shell.rs](../crates/getnotic-app/src/shell.rs#L110)、[echo.rs](../crates/getnotic-app/src/ui/echo.rs#L163)、[meetings/history.rs](../crates/getnotic-app/src/pages/meetings/history.rs#L194) 与 [live_transcription.rs](../crates/getnotic-app/src/pages/live_transcription.rs#L590)。
- 建议：先盘点开始/结束录音、导航、关闭、分页等高频动作，检查它们是否可键盘到达、是否有清楚的焦点/按下/禁用反馈。提高共享 `icon_button` 和关键自定义控件的最小命中区域；若需要支持触屏，再对主要动作采用约 44px 热区。不要把移动端 44pt 作为所有桌面控件的强制尺寸。
- 验证：键盘无鼠标操作（Tab/方向键/Enter/Escape）、可见焦点、触控或高精度缩放下的命中测试；确认放大热区没有覆盖相邻按钮或拖动窗口区域。

## 有条件优化

### P2：Ask 历史列表按全部会话一次性构造元素

Ask 历史先遍历全部会话并生成行，再用 `.children(rows)` 渲染；面板固定为 280px。长期积累大量对话时，初次显示、每次搜索过滤和窄窗口排版都值得压测。搜索还会在会话消息中查找匹配文本，因此成本可能随历史总量增长。

- 证据：[ask/history.rs](../crates/getnotic-app/src/pages/ask/history.rs#L30)、[ask/history.rs](../crates/getnotic-app/src/pages/ask/history.rs#L82) 与 [ask/history.rs](../crates/getnotic-app/src/pages/ask/history.rs#L123)。
- 建议：以 50、500、5,000 个会话做合成数据测试；只有在延迟或滚动性能可复现地变差时，才将该历史改为分段/虚拟列表，并保留日期分组、搜索与当前选择。窗口变窄时也应验证历史栏的可折叠性，而不是继续挤压对话主体。

### P2：会议历史页数增加后会渲染全部页码按钮

每页 10 条，但页脚为每一页生成一个按钮；会议数量持续增加时，分页控件会变得很宽。会议主列表本身已经虚拟化，这里更可能先遇到的是页码控件问题。

- 证据：[meetings/history.rs](../crates/getnotic-app/src/pages/meetings/history.rs#L28)、[meetings/history.rs](../crates/getnotic-app/src/pages/meetings/history.rs#L194) 与 [meetings/history.rs](../crates/getnotic-app/src/pages/meetings/history.rs#L198)。
- 建议：当页数超过少量可见范围时，改为上一页 / 当前页 / 下一页和首末页或省略号；页数较少时保留现有直接跳页操作。用大量会议记录验证本地化标签和窄窗口下页脚不会溢出。

### P2：文字可读性应通过缩放与长文本验证，而不是机械放大字号

基础排版已经集中在 `ty` 尺度（正文 14px、辅助信息 13px、说明文字 11–12px），并有阅读宽度 token。实时转录正文 15px，辅助行更小。小字号本身不等于缺陷，但长时间阅读、不同系统缩放和中英文混排可能暴露可读性或截断问题。

- 证据：[theme.rs](../crates/getnotic-app/src/theme.rs#L186)、[theme.rs](../crates/getnotic-app/src/theme.rs#L199) 与 [live_transcription.rs](../crates/getnotic-app/src/pages/live_transcription.rs#L453)。
- 建议：优先验证正文行高、关键状态和错误文字的对比度、长标题换行/展开，以及 100%/150%/200% 系统缩放；只有确认不可读或被截断时，才调整共享 token 或特定控件。

## 目前不建议投入

- **全局替换固定像素。** 固定值在图标、行高、间距和排版 token 中仍有用途。优先处理窗口下限、固定栏宽和窄窗口组合；保持现有 Flex 流式布局作为默认。
- **把 Flex 普遍改成 Grid。** 侧栏和内容流是一维布局，Flex 更合适。只有实际出现多列对齐或跨列卡片需求时，再检查锁定版本提供的 Grid API，并用小窗口做布局验证。
- **再拆一轮页面组件。** `Workspace` 已分别持有会议、Ask、设置、人员、项目和实时转录页面实体。只有性能追踪显示某个状态变更使无关页面反复构建/绘制时，才进一步缩小订阅或渲染边界。
- **删减 `cx.notify()`。** 它们通常伴随状态变更，盲目删除会造成界面不刷新。性能排查应先定位高频源；实时转录目前有 500ms 计时通知（[live_transcription.rs](../crates/getnotic-app/src/pages/live_transcription.rs#L86)），需要结合实际帧追踪确认是否值得将计时显示和整页更新分开。
- **新增组件库依赖。** 仓库已经使用 GPUI Kit，且工作区固定 `gpui-kit = 0.7.3`（[Cargo.toml](../Cargo.toml#L28)）。新增 Ely 或其他社区库会扩大依赖与兼容验证范围；当前没有证据表明现有控件库缺少本报告所需能力。

## 推荐顺序与验收

1. 修正并验证窗口最小尺寸策略。
2. 为实时字幕构造长数据基准，确定是否需要虚拟化。
3. 对高频自定义控件做键盘焦点和命中区检查，再集中修共享组件。
4. 用合成大数据测 Ask 历史和会议分页；只有复现退化时才重构。
5. 在 Windows、Linux（含不同窗口管理器）和 GPUI macOS 构建上检查缩放、长文本、亮暗主题及键盘操作。

通用 UI/UX Pro Max 指引支持可见焦点、长文本重排和大列表虚拟化；其栈查询不包含 GPUI，因此本报告不把 Web 或移动端阈值直接当成 GPUI 的兼容性结论。仓库锁定的 `gpui-kit` 版本及真实桌面行为仍需在实现前验证。
