我看完了 `/Users/chinaxxren/Desktop/Voice/modureader`。它最值得 GetNotic 学习的地方，不是某个单独功能，而是把“内容、模型、插件、同步、权限、任务、测试”都做成了有边界的系统。

## 一、最值得直接迁移到 GetNotic 的设计

### 1. 把网页抓取拆成“桌面端获取 + 插件解析”

这是最值得学习的部分。

Modu 的网页抓取分成两层：

- 桌面端负责网络请求、跳转、大小限制、超时、取消、域名检查
- 插件只负责把 HTML 转成标题和 Markdown
- 插件不会直接决定最终来源 URL
- 插件拿不到应用密钥、书库权限和其他敏感信息
- 插件解析失败不会破坏原始内容

相关实现：

- [article_capture.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/plugins/article_capture.dart)
- [plugin_article_extractor.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/plugins/plugin_article_extractor.dart)
- [article_capture_page.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/page/plugins/article_capture_page.dart)
- [plugin-script-runtime.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/development/plugin-script-runtime.md)

这和我们现在讨论的 GetNotic 方向高度一致。建议采用：

```text
浏览器扩展
  └─ 只提交 URL、Cookie、当前站点信息

桌面端
  ├─ 读取或保存 Cookie
  ├─ 发起网页请求
  ├─ 处理登录、代理、重定向
  ├─ 下载 HTML 和图片
  ├─ 限制超时、大小和并发
  └─ 调用内容解析器

解析器
  ├─ 平台识别
  ├─ 标题提取
  ├─ 正文提取
  ├─ 无效内容清理
  ├─ 图片地址解析
  └─ Markdown 生成
```

关键点是，扩展不能成为真正的下载主体。扩展只负责补充桌面端无法直接取得的信息。

---

### 2. 插件系统采用“能力声明 + 权限授予”

Modu 没有让插件天然拥有所有权限，而是使用类似下面的能力：

```text
article:capture
article:extract
net:http
library:read
note:read
ai:invoke
translate:invoke
tts:invoke
storage:plugin
```

权限分成两层：

- 安装阶段声明插件需要什么
- 运行阶段用户是否实际授予权限

相关文件：

- [plugin-trust.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/development/plugin-trust.md)
- [plugin_permissions.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/models/plugin_permissions.dart)
- [plugin_network.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/models/plugin_network.dart)
- [plugin_network_guard.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/plugins/plugin_network_guard.dart)

GetNotic 的浏览器扩展、网页抓取器、模型工具都可以采用相同思想：

```text
browser:capture-url
browser:read-cookie
network:download
media:download
web:extract
web:download-images
ai:organize-markdown
note:create
```

尤其是 Cookie 读取权限应该单独设计，不能让任何网页解析逻辑自动拿到全部 Cookie。

---

### 3. 插件运行时必须可取消，并且要防止旧任务回写

Modu 对页面和插件任务使用了多重有效性判断：

- 页面是否仍然存在
- 当前任务是否仍然是最新一代
- 插件是否被禁用
- 插件清单是否发生变化
- 当前权限是否仍然有效
- 用户是否已经点击取消

例如 `ArticleCapturePage` 有 `_generation`，每次新任务都会增加代数。旧任务完成后，如果代数不一致，就不会回写界面。

这正好可以解决 GetNotic 当前网页抓取中的几个问题：

- 返回页面后旧任务继续回填
- 连续点击产生多个结果
- 用户停止后图片仍然继续下载
- 失败后空文本笔记被创建
- 插件提交后旧请求覆盖新请求

建议 GetNotic 所有长任务都统一包含：

```rust
struct TaskContext {
    task_id: TaskId,
    generation: u64,
    cancel_token: CancellationToken,
    owner: TaskOwner,
}
```

回写前统一检查：

```text
任务未取消
任务仍属于当前页面
任务代数仍然匹配
目标记录仍然存在
任务状态仍允许回写
```

---

### 4. 只有成功结果才创建笔记

Modu 的文章抓取流程是：

```text
输入 URL
→ 下载
→ 解析
→ 预览
→ 用户确认保存
→ 导入书架
```

不会在开始抓取时先创建空内容。

这正对应我们之前遇到的 GetNotic 问题：

- 下载失败却创建空文本笔记
- 新建文档后返回产生空笔记
- 网页抓取失败后出现空网络笔记
- 音视频转录失败却创建空音频笔记

建议统一改成临时任务产物：

```text
DownloadTask
  ├─ Pending
  ├─ Fetching
  ├─ Parsing
  ├─ SavingAssets
  ├─ Ready
  ├─ Failed
  └─ Cancelled
```

只有进入 `Ready`，并且正文、标题或转录结果满足最小有效条件时，才创建：

- 文本笔记
- 音频笔记
- 视频笔记
- 网络笔记

---

### 5. 内容抓取和内容整理必须分成两个阶段

Modu 把网页获取和插件转换拆开。我们还可以进一步扩展为：

```text
原始网页
→ 平台解析
→ 内容抽取
→ Markdown 规范化
→ 图片资源本地化
→ AI 整理
→ 最终文本笔记
```

每一步都应该有独立结果和日志。

例如：

```rust
struct WebCaptureResult {
    source_url: String,
    final_url: String,
    title: Option<String>,
    raw_content: String,
    markdown: String,
    local_assets: Vec<AssetRef>,
    platform: Platform,
    extraction_method: ExtractionMethod,
}
```

这样才能区分：

- 抓取失败
- 正文识别失败
- 标题失败
- 图片下载失败
- Markdown 格式错误
- 大模型整理失败

目前 GetNotic 如果直接把抓取结果写入 Markdown，会很难定位究竟是哪一层出了问题。

---

## 二、网页抓取方面值得学习的细节

### 6. 对 URL 做严格校验

Modu 的网页抓取限制了：

- 只允许 HTTPS
- 不允许用户名密码
- 限制 URL 长度
- 清理 Fragment
- 限制重定向次数
- 每次重定向重新验证目标
- 限制响应类型
- 限制响应体大小

相关代码见 [article_capture.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/plugins/article_capture.dart)。

GetNotic 需要把这套规则用于：

- 网页抓取
- 图片下载
- 音视频下载
- Cookie 辅助请求
- 浏览器扩展提交的 URL

尤其是图片下载不能直接信任网页返回的图片 URL。图片 URL 也应该重新执行：

```text
协议校验
域名校验
私有地址检查
响应类型检查
大小检查
重定向检查
```

---

### 7. 重新验证 DNS，防止 SSRF

Modu 的文档明确提到：

- 获取网页时重新验证 DNS
- 连接到经过检查的地址
- 限制 HTTPS
- 不允许插件自行访问任意地址

这对 GetNotic 很重要。因为网页正文中的图片可能指向：

```text
localhost
127.0.0.1
192.168.x.x
10.x.x.x
169.254.x.x
file://
```

如果不做限制，用户抓取普通网页时，程序可能意外访问本机服务或内网地址。

建议统一实现一个 `SafeHttpClient`，供网页、图片、音视频和扩展请求共用。

---

### 8. 限制并发、超时和响应大小

Modu 对文章抓取设置了：

- 最大并发数
- 15 秒超时
- 最大 HTML 大小
- 最大 Markdown 大小
- 最大标题长度
- 最大重定向次数
- 可取消网络连接

GetNotic 目前尤其需要限制图片下载：

```text
单张图片大小
单篇文章图片数量
单篇文章总资源大小
单个任务最大耗时
同一站点并发数
所有任务全局并发数
```

否则公众号、长文章和图片墙页面容易造成：

- 内存暴涨
- 下载任务阻塞
- UI 卡顿
- 任务队列排队过久
- 用户误以为程序失效

---

### 9. 网页图片必须走资源管理流程

Modu 的文章抓取预览默认不会自动请求图片，插件只输出普通图片链接。这个策略更安全，但对 GetNotic 的需求还不够。

GetNotic 应该采用：

```text
图片 URL
→ 下载
→ MIME 校验
→ 文件扩展名校正
→ 生成资源 ID
→ 保存到笔记附件目录
→ Markdown 使用相对路径
```

例如：

```markdown
![图片](assets/image-001.webp)
```

而不是：

```markdown
![图片](https://example.com/image.jpg)
```

资源目录建议与笔记绑定：

```text
notes/
  note-123/
    note.md
    assets/
      image-001.webp
      image-002.jpg
```

这种方式更接近用户手动编辑 Markdown 的体验，也更容易同步、备份和迁移。

---

### 10. 解析器应该可以独立更新

Modu 的网页内容识别、广告过滤、元数据提取和 Markdown 转换都属于插件侧逻辑。

这样做的好处：

- 微信公众号规则变化时无需升级整个桌面端
- X 页面结构变化时只更新解析插件
- 小红书、知乎、微博可以独立维护
- 每个平台可以有单独的回归样本
- 桌面端只维护稳定的运行时和安全边界

GetNotic 可以保留一个内置解析器作为默认实现，同时支持平台规则包：

```text
builtin
platform:x
platform:wechat
platform:xiaohongshu
platform:zhihu
platform:weibo
platform:generic
```

但这里要注意，Modu 的插件体系有较强安全约束。GetNotic 不应该直接允许任意第三方插件访问 Cookie 和文件系统。

---

## 三、模型和 AI 方面值得学习的地方

### 11. 把不同模型职责彻底分开

Modu 文档明确区分：

- 大语言模型
- 向量模型
- OCR 模型
- 翻译模型
- TTS 模型

相关说明见 [FEATURES_zh.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/FEATURES_zh.md)。

GetNotic 之前出现“文本模型和翻译模型是否重复”的问题，Modu 的做法可以参考：

```text
实时转录模型
翻译模型
文本整理模型
总结模型
问答模型
向量模型
语音合成模型
```

不一定每类都必须使用不同模型，但产品层面要保持职责独立。这样可以：

- 为不同任务选择最合适的模型
- 允许用户配置不同供应商
- 支持本地模型和远程模型混用
- 让模型下载和释放更清晰
- 避免一个模型配置影响所有功能

---

### 12. 本地向量索引与正文数据分离

Modu 的向量索引：

- 只保存在本机
- 不参与书库同步
- 不影响普通搜索
- 模型切换后可以重新建立
- 索引损坏时回退到关键词搜索
- 可停止当前任务
- 保留已经完成的索引

相关代码：

- [book_knowledge_index_queue.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/knowledge/book_knowledge_index_queue.dart)
- [book_knowledge_index_service.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/knowledge/book_knowledge_index_service.dart)
- [book_knowledge_retriever.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/knowledge/book_knowledge_retriever.dart)
- [INDEX_SYNC_AND_READING_CONTROLS.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/INDEX_SYNC_AND_READING_CONTROLS.md)

GetNotic 的文本笔记问答可以直接采用这个思路：

```text
笔记正文
  ├─ 原始 Markdown
  ├─ 清理后的文本
  ├─ 分块结果
  ├─ 向量索引
  └─ 问答历史
```

其中：

- 正文属于笔记
- 向量索引属于本机派生数据
- 问答历史属于会话数据
- 模型属于模型管理
- 四者不应该混在一张记录里

---

### 13. 使用后台队列处理向量化

Modu 将向量化设计成队列，而不是点击按钮后同步执行。

建议 GetNotic 也采用：

```text
任务入队
→ 当前任务执行
→ 后续任务等待
→ 可以取消
→ 保留已完成任务
→ 失败任务记录原因
→ 模型切换时标记旧索引失效
```

状态建议：

```text
queued
running
completed
failed
cancelled
stale
```

用户可以看到：

- 正在处理哪条笔记
- 已完成多少
- 失败原因
- 是否需要重新索引
- 是否可以继续问答

---

### 14. 模型下载必须有清单、校验和和镜像

Modu 的模型文档里有几个值得直接借鉴的点：

- 模型有 manifest
- 文件大小和 SHA-256 校验
- 支持多个下载源
- 支持离线导入
- 模型缺失时明确提示
- 模型更换不会自动破坏普通阅读
- 下载和使用过程分开

相关位置：

- [local_embedding_models.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/knowledge/local_embedding_models.dart)
- [embedding_model_manifest.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/knowledge/embedding_model_manifest.dart)
- [MODEL_MIRROR.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/MODEL_MIRROR.md)
- [ocr_model_store.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/ocr/ocr_model_store.dart)

GetNotic 的模型下载可以统一使用：

```text
ModelManifest
  ├─ id
  ├─ version
  ├─ platform
  ├─ backend
  ├─ files
  ├─ size
  ├─ sha256
  ├─ downloadSources
  └─ requirements
```

这比让用户手动放模型文件可靠很多。

---

### 15. 模型任务应该支持停止和资源释放

Modu 的向量化和 OCR 都强调：

- 任务可以停止
- 已完成结果保留
- 未完成任务可以重试
- 模型文件和索引文件分开处理
- 普通阅读不受模型不可用影响

GetNotic 的实时转录、翻译、总结和问答也应该遵守同一套生命周期：

```text
prepare
→ load model
→ warmup
→ run
→ flush
→ stop
→ release
```

用户点击停止时，至少要释放：

- 推理上下文
- 音频缓冲
- WebSocket
- 本地模型 session
- GPU/Metal buffer
- 临时文件
- 任务 token
- 监听器

---

## 四、数据存储和同步方面值得学习的地方

### 16. 数据库打开过程处理并发和失败重试

Modu 的数据库初始化不是简单的：

```dart
openDatabase()
```

它维护了：

- `_opening`
- `_closing`
- 单例数据库句柄
- 打开失败后可重试
- 不在数据库升级事务内部再次打开数据库
- 平台差异化 SQLite 初始化

相关文件：

- [database.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/dao/database.dart)
- [base_dao.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/dao/base_dao.dart)

GetNotic 的 Rust 数据库层同样需要防止：

- 多个页面同时初始化数据库
- 关闭和打开并发
- 迁移过程中读取旧 schema
- 任务失败后数据库句柄处于半开状态
- 页面退出时仍然持有连接

---

### 17. 同步传输的是业务记录，不是整个数据库

Modu 的同步明确采用：

- 稳定业务 ID
- 行级记录
- 同步版本
- 删除记录
- 冲突合并
- 单独同步资产
- 不同步本地路径
- 不同步本地向量索引
- 不直接上传整个数据库

相关文件：

- [row_sync_engine.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/sync/row_sync_engine.dart)
- [row_sync_record.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/sync/row_sync_record.dart)
- [row_sync_store.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/sync/row_sync_store.dart)
- [OBJECT_STORAGE_SYNC.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/OBJECT_STORAGE_SYNC.md)

这对 GetNotic 很重要。建议区分：

```text
同步数据
  ├─ 笔记元数据
  ├─ Markdown 正文
  ├─ 音频转录
  ├─ 问答历史
  └─ 标签和状态

本机派生数据
  ├─ 向量索引
  ├─ 模型文件
  ├─ 缓存
  ├─ 临时音频
  └─ GPU 编译缓存
```

不要把整个 SQLite 数据库直接复制到云端。这样更容易出现版本、锁、WAL 和平台兼容问题。

---

### 18. 同步需要预览、限流和断点恢复

Modu 的同步文档里有很多实际经验：

- 429 和 503 使用 Retry-After
- 有共享冷却时间
- 定时同步不会无限重叠
- 未确认的变更保留到下一次
- 自动同步和手动同步有不同策略
- 支持同步预览
- 同步前置检查
- 记录同步反馈
- 区分普通 WebDAV 和特定服务商限制

相关文件：

- [webdav-request-policy.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/development/webdav-request-policy.md)
- [sync_orchestrator.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/sync/sync_orchestrator.dart)
- [sync_preview.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/sync/sync_preview.dart)

GetNotic 未来做云同步时建议直接预留：

```text
待同步
上传中
服务端确认
冲突
重试等待
本地保留
```

---

### 19. 凭据与普通配置分离

Modu 对设置做了所有权划分：

```text
ai
ai-skills
plugins
vector
ocr
tts
translation
webdav
notes
network
advanced
```

同时将凭据和普通配置分开保存。

相关文件：

- [settings_modules.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/config_transfer/settings_modules.dart)
- [settings_value_validation.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/config_transfer/settings_value_validation.dart)
- [credential_vault.dart](/Users/chinaxxren/Desktop/Voice/modureader/lib/service/security/credential_vault.dart)

GetNotic 应该避免把下面内容混在普通设置 JSON 中：

- API Key
- Cookie
- OAuth Token
- WebSocket Token
- WebDAV 密码
- 模型下载私有凭据

建议：

```text
普通设置
  └─ JSON / 配置文件 / 可导出

敏感设置
  └─ 系统钥匙串或加密存储

网站 Cookie
  └─ 按站点独立保存
```

这也符合你之前提出的“每个网站一个 Cookie”。

---

### 20. 配置导入必须先验证，再写入

Modu 在配置恢复时，会按具体设置类型验证：

- 枚举值
- JSON 结构
- 数字范围
- 模型 ID
- 颜色
- 插件状态
- WebDAV 配置
- AI Provider
- TTS 配置
- CSS 配置

验证失败时，不应把半份配置写入应用。

GetNotic 的配置导入应该采用：

```text
读取文件
→ 解码
→ 校验 schema
→ 校验字段类型
→ 校验范围
→ 校验依赖
→ 构建临时配置
→ 一次性提交
```

---

## 五、UI 和交互方面值得学习的地方

### 21. 设置页面按职责拆分，而不是所有东西堆在一个页面

Modu 的设置划分很清晰：

- AI
- AI 技能
- 向量模型
- OCR 模型
- 翻译
- 朗读
- 同步
- 网络
- 存储
- 插件
- 高级设置

GetNotic 之前已经形成了“模型”和“存储”等菜单，但可以进一步采用“功能入口和资源管理分开”的结构：

```text
设置
├─ 模型
│  ├─ 实时转录
│  ├─ 翻译
│  ├─ 总结
│  ├─ 问答
│  └─ 向量模型
├─ 存储
│  ├─ 模型文件
│  ├─ 笔记资源
│  ├─ 音频缓存
│  └─ 临时文件
├─ 浏览器扩展
├─ 网站 Cookie
├─ 网络与代理
└─ 日志与诊断
```

---

### 22. 自动保存和显式保存按数据类型区分

Modu 的设置审计非常值得借鉴：

- 普通开关立即保存
- 滑块松手时保存
- API 配置完整校验后保存
- 删除、导入、恢复等破坏性操作保留确认
- 自动保存不会自动触发下载或重建索引

相关文档：

- [settings-autosave-audit.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/development/settings-autosave-audit.md)

GetNotic 可以直接采用：

```text
模型选择       立即保存
并发数         松手保存
API 地址       点击测试并保存
模型下载       用户点击后开始
删除模型       二次确认
清理缓存       二次确认
Cookie 更新    收到扩展数据后自动保存
```

---

### 23. 页面生命周期需要和任务生命周期绑定

Modu 在页面退出、应用进入后台和插件被禁用时，会取消任务。

这对 GetNotic 的返回栈尤其有帮助：

```text
打开抓取页面
→ 创建页面任务 owner
→ 返回上级页面
→ 取消或转移任务
→ 禁止旧页面回写 UI
```

不要只依赖 Flutter 或 GPUI 页面销毁。任务必须显式知道自己的 owner。

---

### 24. 统一错误码，而不是直接展示底层异常

Modu 的抓取服务将错误归类为：

```text
url
redirect
network
format
size
busy
timeout
cancelled
upgrade
extract
result
```

用户界面只需要显示可理解的中文提示，日志中再保存详细原因。

GetNotic 也可以把网页抓取失败统一成：

```text
invalid_url
login_required
cookie_expired
network_unreachable
proxy_failed
blocked
unsupported_platform
content_not_found
title_missing
image_failed
parser_failed
model_unavailable
cancelled
timeout
```

这样 Toast、日志、重试按钮和统计都能复用同一套状态。

---

## 六、测试和工程流程方面值得学习的地方

### 25. 不只测试函数，还测试真实流程

Modu 的测试覆盖了：

- 页面交互
- WebView
- JavaScript
- 数据库
- SQLite
- 插件运行时
- 模型下载
- 文件导入
- 网络同步
- 真实解析 fixture
- 各平台构建检查

测试中大量使用真实生产代码和固定 fixture，而不是只测 mock。

GetNotic 目前最需要补的测试是：

```text
扩展提交 URL
→ 桌面端收到请求
→ Toast 显示
→ 任务入队
→ Cookie 读取
→ 网页抓取
→ 图片保存
→ Markdown 生成
→ 成功后创建笔记
```

还需要覆盖：

- 失败不创建空笔记
- 返回页面后任务不回填旧页面
- 重复提交不会重复创建
- 取消后图片下载停止
- Cookie 过期后显示登录提示
- 图片失败不破坏正文
- 标题缺失时生成标题
- Markdown 整理失败时保留原文

---

### 26. 每次修复都留下回归记录

Modu 的 `docs/testing` 目录非常值得学习。

每个修复记录通常包含：

- 问题现象
- 根因
- 修改内容
- 测试命令
- 测试结果
- 尚未验证的内容
- 平台边界
- 是否实际安装或发布

GetNotic 也应该在 `docs/testing/` 建立类似记录：

```text
docs/testing/web-capture-wechat-2026-11-27.md
docs/testing/browser-bridge-toast-2026-11-27.md
docs/testing/empty-note-prevention.md
docs/testing/local-image-markdown.md
```

这能避免以后重复排查同一类问题。

---

### 27. 测试失败时记录“旧代码确实会失败”

Modu 的一些测试文档会说明：

- 修复前测试如何失败
- 修复后如何通过
- 哪个具体回归被捕获

这比单纯写“测试通过”更可靠。

GetNotic 的关键 Bug 应该做到：

```text
回归测试先证明旧实现失败
实现修复
回归测试通过
```

尤其适用于：

- 空笔记
- 图片路径错误
- 返回栈错误
- 浏览器扩展 Toast
- Cookie 未传递
- 微信公众号正文解析失败

---

### 28. 测试环境和生产环境边界写清楚

Modu 会明确说明：

- 通过的是本地 fixture
- 没有调用真实付费 API
- 没有做真实设备验收
- 没有证明所有平台都可用
- 没有证明安装包已经发布

这点非常值得 GetNotic 学习。最终报告应该明确区分：

```text
已编译
已测试
已启动
已手动验证
已安装
已发布
```

不能把“cargo build 成功”写成“用户功能已经验证”。

---

## 七、隐私和安全方面值得学习的地方

### 29. 把隐私边界写成产品规则

Modu 的隐私文档没有只写一句“保护隐私”，而是说明：

- 哪些内容留在本机
- 哪些内容发送给 AI
- 哪些内容参与同步
- 哪些内容不参与同步
- 插件能读取什么
- 诊断日志是否上传
- 用户是否需要主动确认

GetNotic 应该把这些边界写进 [PRIVACY.md](/Users/chinaxxren/Desktop/Voice/lokalbot/PRIVACY.md)，尤其是：

```text
浏览器 Cookie
网页正文
音频文件
转录文本
翻译文本
总结内容
问答内容
模型下载地址
本地模型文件
```

每类数据都应明确：

```text
是否默认本地处理
是否发送远程服务
是否保存
是否同步
是否写入日志
```

---

### 30. 日志不能泄露正文和凭据

Modu 的插件安全文档明确要求：

- 不记录完整提示词
- 不记录完整正文
- 不记录 Cookie
- 不记录 API Key
- 错误日志只记录插件 ID、错误码、域名和状态码

GetNotic 当前抓取公众号、X 和网页时尤其需要避免写入：

- Cookie
- Authorization
- 完整 HTML
- 完整音频 URL 中的 Token
- 文章正文
- 用户问答内容

建议日志默认只输出：

```text
task_id
platform
host
stage
status
error_code
elapsed_ms
bytes
asset_count
```

---

### 31. 插件存储需要隔离

Modu 的插件存储目录是每个插件独立的：

```text
plugins/.data/<pluginId>
```

插件只能访问自己的文件，不能修改插件安装包，也不能写任意路径。

GetNotic 如果未来加入平台解析插件、下载器插件或模型插件，也要使用：

```text
plugins/<plugin-id>/data
plugins/<plugin-id>/cache
plugins/<plugin-id>/logs
```

而不是让插件直接访问整个应用数据目录。

---

## 八、跨平台设计方面值得学习的地方

### 32. 把平台差异封装在服务层

Modu 同时支持：

- Android
- iOS
- macOS
- Windows
- Linux
- HarmonyOS

平台差异主要集中在：

- SQLite
- 文件路径
- WebView
- TTS
- OCR
- ONNX
- 权限
- 分享入口
- 文件导入

GetNotic 目前正在处理 macOS Metal、CPU、GPU、本地模型和资源释放问题，也应该避免到处写平台判断。

建议抽象：

```rust
trait InferenceBackend
trait ModelStorage
trait BrowserCookieProvider
trait WebCaptureTransport
trait NotificationPresenter
trait FilePicker
```

然后实现：

```text
macOS
Windows
Linux
```

而不是在业务代码中重复：

```rust
if macos { ... }
else if windows { ... }
else { ... }
```

---

### 33. 平台能力不支持时要优雅降级

Modu 的设计不是“所有功能必须在所有平台都一样”，而是：

- 不支持时明确隐藏或禁用
- 普通阅读不依赖 AI
- 模型不可用时回退关键词搜索
- OCR 不可用时保留原始图片
- 同步失败时保留本地修改
- 不支持某插件能力时拒绝安装或提示升级

GetNotic 的本地模型选择也可以这样设计：

```text
Metal 可用 → Metal
GPU 可用 → GPU
GPU 不足 → CPU
模型不支持当前后端 → 选择兼容模型
模型加载失败 → 显示原因并保留其他功能可用
```

---

## 九、文档和项目治理方面值得学习的地方

### 34. 文档不是宣传稿，而是实现边界

`FEATURES_zh.md` 有一个很好的特点，它会明确写：

- 支持什么
- 不支持什么
- 哪些行为取决于设备
- 哪些功能没有经过实机验证
- 哪些功能只是当前版本行为
- 修改代码后需要重新核对

这比“支持网页抓取、支持 AI、支持同步”这种宽泛描述可靠得多。

GetNotic 可以为每个重要功能建立：

```text
功能入口
数据流
支持平台
需要配置
默认行为
失败行为
本地/远程边界
测试状态
```

---

### 35. 重大架构决定写成决策表

Modu 的插件系统文档使用了决策表：

| 决策 | 方案 | 原因 |
|---|---|---|
| 插件能力 | 字符串能力令牌 | 后续可扩展 |
| 未知能力 | 拒绝安装 | 安全优先 |
| 未知贡献类型 | 忽略并警告 | 保持兼容 |
| 插件状态 | 单独存储 | 避免数据库迁移 |
| 用户修改 | 快照加哈希 | 卸载不覆盖用户内容 |

GetNotic 也应该把以下决定写下来：

- 网页抓取由谁负责
- Cookie 如何存储
- 什么时候创建笔记
- 图片如何保存
- 失败如何重试
- AI 整理是否可选
- 模型如何释放
- 插件能访问什么
- Toast 由谁触发
- 扩展和桌面端如何分工

这能避免后续不断推翻之前的实现。

---

### 36. 清理无用代码和依赖

Modu 有专门的项目审计和清理记录，删除：

- 无调用的构建脚本
- 过期发布文件
- 无用资源
- 历史包装工具
- 不再使用的依赖

相关文件：

- [PROJECT_AUDIT.md](/Users/chinaxxren/Desktop/Voice/modureader/docs/PROJECT_AUDIT.md)
- [CONTRIBUTING_zh.md](/Users/chinaxxren/Desktop/Voice/modureader/CONTRIBUTING_zh.md)

GetNotic 现在有网页抓取、浏览器扩展、模型、下载、翻译、转录等多条功能线，长期很容易出现：

- 两套下载逻辑
- 两套 Cookie 逻辑
- 两套 Toast
- 两套任务状态
- 多个 Markdown 转换器
- 已经不用但仍保留的 Groq 适配器
- 旧模型后端残留

建议后续每完成一个功能，就检查是否可以合并已有逻辑。

---

## 十、对 GetNotic 最有价值的落地顺序

我建议优先学习和迁移以下 10 项：

### 第一优先级

1. **任务状态机**
2. **取消与代数校验**
3. **成功后才创建笔记**
4. **网页抓取和 Markdown 生成分层**
5. **图片本地资源目录**
6. **统一错误码**
7. **扩展只提供 URL 和 Cookie**
8. **每站点 Cookie 隔离保存**
9. **统一安全网络客户端**
10. **抓取流程的回归测试**

### 第二优先级

11. 插件能力和权限系统  
12. 模型 manifest 和 SHA-256 校验  
13. 模型下载源和离线导入  
14. 向量索引与正文分离  
15. 后台任务队列  
16. 配置导入验证  
17. 凭据与普通设置分离  
18. 日志脱敏  
19. 同步业务记录而不是整个数据库  
20. 文档化测试结果  

### 第三优先级

21. 平台后端抽象  
22. 统一插件存储目录  
23. 插件可独立更新  
24. UI 任务中心  
25. 任务恢复和失败重试  
26. 数据库打开并发保护  
27. 自动保存规则  
28. 资源空间统计  
29. 完整备份恢复  
30. 多平台能力矩阵  

## 不建议直接照搬的部分

Modu 有些做法适合阅读器，不一定适合 GetNotic：

- Flutter 的 Provider/Riverpod 结构不能直接复制到 Rust GPUI
- EPUB 书籍转换逻辑不能直接作为文本笔记存储模型
- 插件脚本运行时对 GetNotic 当前需求可能偏重
- 复杂的插件市场和签名系统可以后置
- WebDAV 和对象存储同步不应该早于本地任务稳定
- 文章抓取插件不能直接照搬“只抓 HTML 不下载图片”的默认行为，因为 GetNotic 明确需要本地 Markdown 图片资源

## 最终判断

Modu 最值得 GetNotic 学习的是这五条：

1. **任务有明确生命周期**
2. **内容获取、解析、资源保存、AI 整理分层**
3. **失败不会创建空数据**
4. **权限、凭据、日志和插件能力严格隔离**
5. **每个用户问题都留下可重复的回归测试**

如果按照这些原则整理 GetNotic，当前网页抓取、音视频下载、本地转录、翻译、总结、问答和模型管理可以共用一套任务基础设施，而不需要继续发展成多套互相重复的实现。