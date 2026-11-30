# GetNotic Linux 与 Windows 版

[English](README.md) · 简体中文

GetNotic 是基于 [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui) 和 [GPUI Kit](https://github.com/longbridge/gpui-kit) 构建的 Rust 原生桌面应用。它可以录制会议，通过 GetNotic 服务实时转录 PCM 音频，也可以使用本地语音模型。转录和总结保存在本机。

目前处于 **Alpha** 阶段：Windows 构建尚未签名，Linux 上的部分功能取决于桌面环境。Rust/GPUI 版本也可以在 macOS 上运行，但仍需验证硬件兼容性和系统权限。

### GetNotic 远程转录

各桌面平台都内置了 GetNotic WebSocket 转录后端。处理会议前，配置服务端 URL，并将 JWT 存入系统凭据存储：

```text
GETNOTIC_TRANSCRIPTION_WS_URL=wss://your-host/ws/transcription
```

应用不从 `settings.json` 读取令牌，也不把令牌写入日志。录音结束后，处理流程发送 16 kHz 单声道 PCM 音轨，将最终结果转换为本地 `Transcript` 格式，再建立索引和生成总结。没有配置远程 URL 或令牌时，使用设备上的语音模型。

文本笔记、文件夹、回收站条目及界面元数据存放在文档库的 `library.sqlite3` 中。编辑器使用原生块模型，DocxXML 是数据库中的内部序列化格式，不是每篇笔记一个文件。图片和崩溃恢复副本仍保存在资料库的文件目录中。

文本笔记可直接导入 Markdown（`.md`、`.markdown`、`.mark`）、纯文本（`.txt`）和 DocxXML（`.xml`）。以下格式可在本地转换为可编辑笔记，单个源文件上限为 64 MiB：

| 格式 | 扩展名 |
| --- | --- |
| Word | `.doc`、`.docx`、`.docm` |
| PowerPoint | `.ppt`、`.pps`、`.pot`、`.pptx`、`.pptm`、`.ppsx`、`.ppsm` |
| Excel | `.xls`、`.xlsx`、`.xlsm`、`.xlsb` |
| OpenDocument | `.odt`、`.ods`、`.odp` |
| 富文本、EPUB、CSV | `.rtf`、`.epub`、`.csv` |
| PDF（含使用本地 OCR 的扫描页） | `.pdf` |

转换不会保留原排版或内嵌图片。应用优先读取原生文本层；没有可用文本的页面使用可选的 PDFium 运行组件在本机渲染，再由 PP-OCRv6 Small 识别，PDF 页面和识别文字不会上传。两项资源均需在「设置 → 本地资源」中明确下载。

## 平台支持

| 功能 | Linux | Windows | 说明 |
| --- | --- | --- | --- |
| 会议录制：麦克风与系统音频 | 支持，使用 PulseAudio/PipeWire 监听源 | 支持，使用 WASAPI loopback | 无需机器人入会。音轨为 16 kHz WAV；在 macOS 录制的 AAC `.m4a` 也可播放和转录。崩溃或断电中断的录音会在重启后以最后一段音频收尾，再正常处理。 |
| 本地转录 | 支持 | 支持 | 使用 sherpa-onnx，默认 Qwen3-ASR 0.6B。可选 Qwen3-ASR 1.7B、Nemotron 3.5 ASR 0.6B、Parakeet v3、SenseVoice、Whisper turbo、Whisper large-v3。Qwen3-ASR 1.7B 下载约 2.4 GB；Whisper large-v3 的内存占用较高。Nemotron 使用 560 ms 流式版本。说话人分离使用 pyannote 分段及 TitaNet 嵌入。 |
| 笔记、待办、决策、每日摘要、项目笔记、跟进草稿 | 支持 | 支持 | 沿用 macOS 版提示词，可由内置 llama.cpp、Ollama、经授权的 OpenAI 兼容服务或 ChatGPT/Claude 订阅运行。跟进草稿只由本机模型生成，GetNotic 不会发送。 |
| 关键词与语义搜索 | 支持 | 支持 | 使用 SQLite FTS5 和 EmbeddingGemma 向量，后台更新。 |
| 手动录制 | 支持 | 支持 | 只在用户选择录制时开始。 |
| 系统托盘、登录时启动 | 支持，GNOME 需 AppIndicator 扩展 | 支持 | Linux 使用 StatusNotifierItem。 |
| `getnotic-cli` 与 MCP | 支持 | 支持 | 只读，默认关闭；可在「设置 → 隐私与数据」授权。 |
| 签名更新 | 支持 `install.sh` 安装或从解压目录运行的版本 | 支持安装程序安装或从解压目录运行的版本 | 每天检查，只有选择安装并重启时才更新。软件包安装使用包管理器更新；其他受保护目录中的副本会提供下载入口。 |
| 录制期间预览转录 | 支持 | 支持 | 在会议界面主动开启。音轨按停顿切为 4–12 秒的片段，显示为「我」和「远端说话人」；会议结束后替换为完整转录。 |
| 导入录音与合并会议 | 支持 | 支持 | 从会议工具栏选择或拖入 MP3/MPEG/MPGA、M4A/AAC、MP4/MOV、WAV、AIFF、CAF、FLAC、Ogg Vorbis、MKV；不支持 Opus/WebM。音轨混入 `system.wav`，继续本地处理。可用 Ctrl 或 Shift 多选以合并时间线，并可撤销。 |

## 文本推理服务

### NVIDIA CUDA（实验性）

Rust 应用在各平台固定使用 llama.cpp [`b12441`](https://github.com/ggml-org/llama.cpp/releases/tag/b12441)，校验安装包的体积和 SHA-256。已下载的模型可复用，运行时安装到独立的版本目录。「设置 → 模型 → llama.cpp」提供实验性 CUDA；转录与说话人分离仍使用各自的 CPU 引擎。

应用通过 `nvidia-smi` 读取驱动版本及 GPU 算力，在固定的构建中选择：

| 构建 | 预编译内核 | 其他 GPU（由 PTX 编译） |
| --- | --- | --- |
| CUDA 13.5 | RTX 30、40、50 系列及 GB300（算力 8.6、8.9、10.3、12.x），需 CUDA 13.0+ 驱动（R580+） | Turing、A100、H100 及更新 GPU，需 CUDA 13.5+ 驱动 |
| CUDA 12.8（Linux）/ 12.4（Windows） | RTX 30、40 系列，需 CUDA 12.0+ 驱动（R525+） | Maxwell、Pascal、Volta、Turing 及更新 GPU，需 CUDA 12.8 / 12.4+ 驱动 |

按照 [NVIDIA 次版本兼容规则](https://docs.nvidia.com/deploy/cuda-compatibility/minor-version-compatibility.html)，同一 CUDA 大版本的预编译内核和 PTX 编译对驱动版本的要求不同。GetNotic 选择电脑中所有 NVIDIA GPU 都能运行的较新构建；没有 `nvidia-smi` 时，选择驱动能够编译其 PTX 的构建。排查时可用 `GETNOTIC_CUDA_RUNTIME=13.5`、`12.8` 或 `12.4` 指定版本。能否启用 CUDA 仍取决于能否检测到设备并将模型加载到 GPU。旧 GPU 或低于 CUDA 12.0 的驱动可以继续使用 Vulkan 或 CPU。「自动」暂不选 CUDA。

GetNotic 优先复用兼容的系统 CUDA 库，否则会下载固定版本的 CUDA 运行库、cuBLAS 和 cuBLASLt，无需安装完整 CUDA 工具包。Linux 全量下载约为 647 MB（13.5）或 794 MB（12.8）；Windows 约为 630 MB（13.5）或 712 MB（12.4）。复用系统库时，只需下载服务器包：约 203–204 MB（13.5）、200 MB（12.8）或 320 MB（12.4），均不含模型。未完成校验的安装不会标为已就绪。

切换后端时，正在进行的请求会先完成，之后加载模型时切换。CUDA 就绪前仍使用原 Vulkan 或 CPU 运行时，后台任务不会主动下载 CUDA。在「设置 → 模型 → llama.cpp」可开始准备。如果 GPU 最终检查失败，应用保留已校验的文件；「重新检查」会重跑探测，并可修复缺失的系统库。明确选了 CUDA 但无法加速时会报告错误，可手动切换回「自动」、Vulkan 或 CPU。模型存储页面会保留各运行时目录的列表。

英文 README 中的 NVIDIA 实测早于 `b12441`，不能证明这个构建已在这些设备上验证。验证时使用独立的 `GETNOTIC_E2E_ROOT` 和 `GETNOTIC_E2E_BACKEND=cuda` 运行默认跳过的运行时测试，检查模型是否实际加载到 GPU，而不仅是能否生成文本。具体硬件和基准数据见[英文 CUDA 章节](README.md#nvidia-cuda-experimental)。

### 其他文本推理服务

总结、问答等功能默认使用内置文本模型。「设置 → 模型 → 连接」也可以配置以下服务：

- **OpenAI 兼容服务**：支持 `/v1` 端点，例如 OpenRouter、OpenAI、Cerebras、LM Studio 或 llama-server。OpenRouter 默认仅使用不收集推理数据的提供商端点，除非选择遵循 OpenRouter 账号的隐私设置。`api.anthropic.com` 使用 Anthropic Messages API，支持结构化输出、推理强度及提示缓存。
- **Ollama**：可在本机或另一台机器运行。
- **ChatGPT 订阅**：通过浏览器登录，回调到 `127.0.0.1`；请求发往 Responses API，计入订阅用量。凭据只保存在系统凭据存储。Linux 若没有 GNOME Keyring、KWallet 等 Secret Service，则无法使用此方式。
- **Claude 订阅**：使用用户安装且已登录的 Claude Code（PATH 中的 `claude`、`~/.local/bin` 中的程序或 Windows 上 npm 安装的 `claude.cmd`），禁用工具、MCP、设置和会话历史。GetNotic 不读取 Claude 凭据。

选择远程服务或订阅后，相关功能的上下文可能发给该服务。全局问答默认使用为会议选定的文本模型；输入区可以临时在同一提供商下选择其他模型和推理强度。

知识图谱和全局问答只索引本地文本笔记及语音笔记中的笔记、转录和总结，不包括旧 Wiki 页面和屏幕记忆。保存、重命名、导入、移入回收站和恢复文档会让索引失效；关键词来源和关联一并替换，问答等待索引更新后才搜索。

启用语义搜索且已安装本地嵌入模型时，问答结合关键词和语义匹配，不会为此自动下载模型。模型不可用时改用关键词搜索；未变更的笔记复用原向量。回答仍由所选推理服务生成。图谱加载、筛选和布局在后台运行，超过 240 个节点的社区采用有限布局，关系仍可访问。「显示未关联笔记」对各层级都有效。

## 安装

从 [GitHub Releases](https://github.com/chinaxxren/getnotic-rs/releases) 下载对应平台的包。同一版本下会列出 Linux、Windows 和 Apple Silicon / Intel 的 macOS 包。若所需包尚未提供，可使用 CI 产物 `getnotic-linux-x86_64`、`getnotic-windows-x86_64` 或[从源码构建](#从源码构建)。

- **macOS**：解压 Apple Silicon (`arm64`) 或 Intel (`x86_64`) ZIP，将 `GetNotic.app` 移入「应用程序」。若首次启动被 Gatekeeper 拦下，按住 Control 点击应用并选择「打开」，或在「系统设置 → 隐私与安全性」中查看对应提示。
- **Linux（x86_64）**：解压 `GetNotic-<version>-linux-x86_64.tar.gz`，运行 `./install.sh`。它将 `getnotic` 和 `getnotic-cli` 装到 `~/.local/bin`，并添加应用菜单入口。需要 Vulkan 或 OpenGL 驱动（例如 Mesa）、PulseAudio 或 PipeWire；内置模型还需要 GCC OpenMP（Debian/Ubuntu 为 `libgomp1`，Fedora/Arch 为 `libgomp`）。
- **Windows 10/11（x64）**：运行 `GetNotic-<version>-windows-x86_64-setup.exe`，以当前用户身份安装到 `%LOCALAPPDATA%\Programs\GetNotic`，无需管理员权限；卸载会保留资料库。也可解压便携 ZIP 后运行 `getnotic.exe`。两种包目前都未签名，SmartScreen 可能提示确认。

Linux 也可使用发布页上的软件包安装到 `/usr/bin`，由包管理器处理依赖：

| 发行版 | 文件和安装命令 |
| --- | --- |
| Debian / Ubuntu | `GetNotic-<version>-linux-amd64.deb`；`sudo apt install ./GetNotic-…deb` |
| Fedora / openSUSE | `GetNotic-<version>-linux-x86_64.rpm`；`sudo dnf install ./GetNotic-…rpm` |
| Arch | `GetNotic-<version>-linux-x86_64.pkg.tar.zst`；`sudo pacman -U ./GetNotic-…zst` |

`.deb` 及 Fedora 上的 `.rpm` 会添加 `pkg.getnotic.com` 软件源，后续可通过 `sudo apt upgrade` 或 `sudo dnf upgrade` 更新。发布页上的 Arch 软件包不关联软件源，更新时需下载新包再安装。

### Omarchy 和其他 Hyprland 桌面

[Omarchy](https://omarchy.org) 已包含 GetNotic 在 Wayland 上使用的组件：提供屏幕上下文的 `grim`、提供会议音频的 PipeWire，以及 Hyprland 桌面门户。Omarchy 和其他 Arch 系统可从发布页下载 Arch 包：

```bash
v=$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/stevyhacker/GetNotic/releases/latest); v=${v##*/v}
curl -fLO "https://github.com/stevyhacker/GetNotic/releases/download/v$v/GetNotic-$v-linux-x86_64.pkg.tar.zst"
sudo pacman -U "./GetNotic-$v-linux-x86_64.pkg.tar.zst"
```

先下载到本地再运行 `pacman -U`，因为传入 URL 时 pacman 也会请求发布页未提供的签名文件。也可从 `.tar.gz` 运行 `./install.sh`。安装后可通过应用启动器打开 GetNotic；托盘图标出现在 Omarchy 状态栏，听写浮窗不会作为平铺窗口。

Hyprland 的全局快捷键在 `~/.config/hypr/bindings.lua` 或 `hyprland.conf` 配置。通过 `./install.sh` 安装后，可在绑定中写 `~/.local/bin/getnotic`，避免 Hyprland 的 PATH 不含该目录。相关说明也见[英文 Hyprland 章节](README.md#omarchy-and-other-hyprland-desktops)。

### 更新

「设置 → 通用 → 更新」中的自动检查默认开启，应用启动时和之后每天检查一次。也可点「检查更新」手动检查。发现更新只提示，不自动安装；选择「安装并重新启动」，或在终端运行 `getnotic install-update`。可用 `getnotic --version` 或 `getnotic-cli --version` 确认版本。Windows GUI 无控制台时可运行 `getnotic.exe --version | Write-Output`。

更新在解包前检查文件体积、SHA-256 和 Ed25519 签名，替换应用与 CLI，停止本地模型服务和 Agent Mode，再启动新版本，不修改资料库。Linux 会更新 `install.sh` 创建的菜单项与图标；Windows 正在运行的 CLI/MCP 会继续运行，旧文件在后续启动时清理。

应用不能覆盖自身文件时会给出更新命令或下载入口。通过软件包安装时，可用 `pacman -Qo`、`dpkg-query -S`、`rpm -qf` 确认来源；通过软件源安装的版本使用包管理器更新。发布页的 Arch 包可通过 `sudo pacman -U ./GetNotic-<version>-linux-x86_64.pkg.tar.zst` 安装新版本。调试构建不会更新。

APT 软件源为 `/etc/apt/sources.list.d/getnotic.sources`，密钥在 `/usr/share/keyrings`；DNF 软件源为 `/etc/yum.repos.d/getnotic.repo`，密钥在 `/etc/pki/rpm-gpg`。升级不会覆盖用户对这些文件的修改；用 `Enabled: no` 或 `enabled=0` 停止对应源的更新。软件源保留三个稳定版本，不含预发行版。openSUSE 的 zypper 不读取 `/etc/yum.repos.d`，因此需按提示手动安装新包。

首次启动可选择界面语言并检查麦克风和系统音频。转录、总结和语义搜索模型可随后在「设置 → 模型」选择和下载。在「设置 → 存储」可导入目录中已固定校验值的 GGUF、CPU/Vulkan llama.cpp 运行时压缩包、语音模型 archive/单文件，也可导入多文件语音模型。多文件语音模型需要一次选齐对应文件，应用会逐个核对大小和 SHA-256。资料库默认位于 Linux 的 `~/.local/share/GetNotic` 或 Windows 的 `%LOCALAPPDATA%\GetNotic`。可用 `GETNOTIC_STORAGE_ROOT` 或 `--getnotic-storage-root <dir>` 指定目录。日志在资料库的 `logs` 文件夹中。

「设置 → 存储」也会显示应用更新缓存的占用。更新程序空闲时，可以点击「清理更新缓存」删除临时更新文件。再次安装未完成的更新时会重新下载。

## 实时 WebSocket 转录与翻译

官方与本地录制共用 Rust WebSocket 客户端、PCM 分块、`transcription` 事件解析、说话人轮次合并、`LivePreview` 渲染及转录存储。本地服务绑定到 `127.0.0.1` 上的临时端口，使用录制专属的 bearer token，拒绝浏览器来源，生命周期与录制（包括重连）一致。不会创建官方会议、上传笔记或启动 Python 服务。

客户端以 120 ms 帧发送 16 kHz 单声道 `pcm_s16le`，使用 `start`、`pause`、`resume`、`stop` 命令。服务返回 `started`、`resumed`、`transcription`、`stopped`。译文仍通过 `transcription` 事件发送，其中 `translation_status: "translation"`，并沿用原来的 `utterance_id`。客户端也支持经授权的 `/ws/stop` HTTP 兜底。实时流混合麦克风与系统音频，本地实时识别目前将混音标为未知说话人；本地批量转录可按各音轨分组，不会仅凭麦克风来源把某个声音认成用户本人。

远程选项支持 **Deepgram Nova-3** 和 **Groq**。在「设置 → 模型 → 实时转录模型 → 远程」保存对应配置后再录制。Groq 在录制时提交约四秒的 WAV 片段，并在同一个 WebSocket 上输出结果。源语言非英语且目标为英语时可用 Groq 翻译；其他目标语言使用本地模型。Deepgram 使用本地翻译。两者都不接收用于批量转录或重试的已有录音。

本地录制前需下载转录模型。ASR 工作线程在会话开始时加载模型，暂停期间保留模型。Nemotron 等原生流式模型保持同一解码流，先发 `temp`，在端点、暂停或停止时提交 `text`；临时结果和正式结果使用相同 ID。Qwen3-ASR、Whisper 等非流式模型在缓冲两秒后开始找停顿，并在累积六秒前开始解码，不逐帧重解整段录音。固定版本的 sherpa 运行时仍使用 CPU。

### 本地翻译模型

翻译模型独立于总结模型，可在「设置 → 模型 → 翻译模型」选择、下载并查看校验后的安装状态：

| 翻译模型 | 下载大小 | 本地引擎 |
| --- | --- | --- |
| Hy-MT2 1.8B Q4_K_M（默认） | 1.13 GB | llama.cpp |


设置项 `translationModelId` 不改变总结模型和提供商。GetNotic 官方 WebSocket 自行返回译文，Deepgram 使用本地翻译模型。

macOS 26 及以上的受支持设备提供 **Apple Speech** 本地实时转录和独立的 **Apple Translation**。分别选取原文语言和不同的目标语言，点击模型行的「下载」以准备语言资源。系统管理资源且可能请求下载授权。实时结果仍走同一个本机 WebSocket，Apple Translation 只接收正式原文。缺翻译资源时保留原文和待翻译任务；导入和恢复仍使用已选的文件转录模型。

在已安装英语识别资源的 Mac 上，可用含单词 “meeting” 的测试音频验证 Apple Speech：

```bash
GETNOTIC_REPLAY_WAV=/path/to/english-speech.wav \
cargo test -p getnotic-engine replay_apple_speech_over_shared_websocket -- --ignored --nocapture
```

Hy-MT2 在现有 llama.cpp 运行时中使用单独的翻译角色，具备 4,096 token 上下文和 60 秒空闲卸载。两种模型并用可能提高内存或显存占用。内部推理服务绑定到回环端口 17874（加上 `GETNOTIC_PORT_OFFSET`），使用随机 bearer token，不另开客户端 WebSocket。Hy-MT2 的 GGUF 固定上游版本、大小与 SHA-256，缺文件不会回退到远程推理。模型仅处理已提交的句子，使用完整语言名、受限术语和最近两组成功译文作为提示；过长子句限制在 384 字符，拒绝空白或截断响应。不启用 AlignAtt 注意力头校准。

将固定版本的 GGUF 放入隔离测试库的 `models/`，可通过共享 WebSocket 测试真实的 Hy-MT2 模型：

```bash
GETNOTIC_MT_TEST_ROOT=/path/to/test-library GETNOTIC_PORT_OFFSET=1000 \
cargo test -p getnotic-engine installed_hy_mt_translates_both_directions_over_the_shared_socket -- --ignored --nocapture
```


已提交原文和待翻译任务会写入 SQLite。翻译慢或失败不会丢弃待处理句子或阻塞 ASR；停止时先处理剩余音频，转录结束后再给翻译最多两秒，剩余任务交给持久队列，重启后也可继续。连续失败三次后等待手动重试。取消不能中断正在加载模型或执行的原生推理；卡住的翻译 HTTP 请求可能等到底层超时，但不会拖住停止录音。

音频缓冲上限按采样数计为 30 秒。暂停和停止指令不会因音频队列已满而丢弃。溢出会明确结束实时会话并保留 WAV 作批处理恢复。客户端的停止确认上限为 60 秒，完整记录不受 400 行预览限制。恢复使用该录音之前的本地 ASR 模型；转录变化时，重用相同文字及时间范围的已有译文，其余内容重新入队。若禁用保留音频，完整转录成功后才移除临时音频。

日志只记录回调耗时、ASR 耗时和实时因子、最近 256 次调用的 p95、排队音频与待翻译数量峰值，不含原文和音频。这些数据不等同于界面渲染或端到端延迟。回放测试覆盖过载、临时与正式结果修订、暂停恢复、翻译补偿、取消和 SQLite 重启恢复。可用自己提供的语音 WAV 测量已安装模型：

```sh
GETNOTIC_REPLAY_ROOT=/path/to/model-library \
GETNOTIC_REPLAY_MODEL=nemotron-3.5-asr-0.6b \
GETNOTIC_REPLAY_WAV=/path/to/fixture.wav RUST_LOG=info \
cargo test -p getnotic-engine --release replay_installed_model_over_websocket -- --ignored --nocapture
```

模型 ID 可在「设置 → 模型」查看。回放以实时速度发送 120 ms 帧，不保存会议，用于测量 ASR 和传输。语音 `evaluate` 示例可用带标注的样本测量准确率。

## 从源码构建


```bash
# Ubuntu/Debian build dependencies
sudo apt-get install -y libxkbcommon-x11-dev libwayland-dev libvulkan1 libfontconfig-dev \
  libasound2-dev libxcb1-dev libx11-xcb-dev libssl-dev pkg-config clang

cargo run -p getnotic-app            # the app (binary: getnotic)
cargo run -p getnotic-cli -- list    # the CLI
cargo test --workspace
scripts/package.sh                   # release archive in dist/
```

Windows 需要 Rust 1.99.1、Visual Studio 2022 Build Tools（C++ 工作负载和 Windows SDK）、CMake 和 Inno Setup 6。仅构建 Windows 安装程序时，在当前目录运行：

```powershell
.\scripts\package-windows.ps1
```

如果被 PowerShell 执行策略拦下，可只对这次进程执行使用下列命令，不改变系统执行策略：

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-windows.ps1
```

脚本构建应用和 CLI，准备必要运行时与许可文件，生成 `dist\GetNotic-<version>-windows-x86_64-setup.exe`，不生成 ZIP 或发布版本。无法自动找到 Visual C++ 运行库时设置 `VC_REDIST_DIR`；若 Inno Setup 装在非标准路径，可设置 `ISCC`。仓库中的部分 macOS 测试文件名不能在 Windows 上创建，可只检出 `getnotic-rs/`，参见 `.github/workflows/linux-windows.yml`。

不打开界面也可检查会议处理流程：下载默认模型、转录并写入笔记和转录结果。

```bash
cargo run -p getnotic-engine --example process_meeting -- <library> mic.wav system.wav \
  --prepare
```

## 网络笔记

在「功能 → 网络笔记」中点「添加下载」，默认打开「音视频」标签。每行粘贴一个 HTTP(S) 链接，再点「下载」加入队列。无效链接保留在输入框中供修改。列表显示标题、状态和时间，可从「更多操作 → 下载详情」查看错误、翻译语言和重试选项，也可取消任务。一次处理一个任务，失败不会挡住下一条。删除任务记录不删除已保存的笔记或视频。进度百分比对应当前媒体流，而非整个流程；重启后未完成的任务显示为中断，需要手动重试。

本地笔记的「链接下载」打开同一页面，官方笔记仍走「上传文件」。音视频先尝试获取字幕：优先所选语言，人工字幕优于自动字幕。获取到可用字幕即可创建笔记；没有字幕时，音频暂存在笔记库之外，等本地转录得到文字后再创建语音笔记。转录失败可用暂存音频重试，移除任务会清理暂存音频。不调用官方导入 API。保存笔记后可从「更多操作」另行「保存视频」，不会覆盖现有文件。

缺工具时可点「安装并继续」。应用在 macOS、Windows 和 Linux（x86-64 或 ARM64）从 GitHub 获取固定版本的 `yt-dlp`、FFmpeg 与 `ffprobe` 或 Deno，核对大小和 SHA-256，验证可运行后放在资料库的 `runtimes/link-download`，并让等待该工具的其他公开任务重新排队。不会修改 PATH，也不会打包或自动更新这些二进制。已装系统工具仍可用，包括 macOS 的 Homebrew 默认目录。FFmpeg 用于提取音频或导出视频；只有下载器报告缺 JavaScript 运行时时才提供 Deno。字幕导入不需要模型；音频转录缺模型时，可在页面下载后重试。

字幕导入或音频转录完成后，按 `auto_summarize` 设置进入持久处理队列。可在「添加下载」选择本地翻译语言；默认简体中文，选择「不翻译」只影响本批。该项独立于实时翻译设置，重试和重启后仍有效。源语言来自实际字幕或转录，不取麦克风语言；源和目标相同时跳过。内置模型先生成总结再翻译；缺模型时任务等待，不会自动下载或使用远程推理。对已有笔记执行「生成总结」或「重试」时，可补建翻译任务，无需重新下载媒体。

从桌面端「添加下载」提交的音视频先匿名尝试；如果因登录或访问限制失败，并且用户仍在下载页面，则可使用默认浏览器的最近配置文件重试一次。扩展提交网页或音视频时，通过用户点击触发的 `activeTab` 临时访问权限自动附上当前 HTTPS 站点 Cookie；不会额外逐站点弹框。站点 Cookie 同时供桌面端网页抓取和媒体下载复用。扩展声明 `cookies` API 权限，但不请求对所有网站的持续访问权限。默认浏览器回退支持 Chrome、Chromium、Edge、Brave、Firefox，以及 macOS 上的 Safari；加密、系统权限或站点限制可能导致读取失败。离开页面会取消使用浏览器授权的工作并清除授权，公开任务仍可继续。

排查时在资料库的 `logs/getnotic.log` 中搜索 `getnotic_engine::link_download`，通过 `run_id` 关联阶段、子进程结果和登录重试。日志记录 `http_403`、`cookie_decryption` 等错误标记，不保留下载器原始输出。应用禁用用户自定义 yt-dlp 配置和插件，不支持播放列表及直播流。

从浏览器扩展提交 HTTPS 网页或音视频时，用户点击扩展会让浏览器临时开放当前标签页；扩展读取该站点适用的 Cookie 并与 URL 一起交给桌面端，不再额外逐站点弹授权框。扩展声明 `cookies` API 权限，但不请求对所有网站的持续访问权限。GetNotic 校验后按主机名在系统凭据库保存一份，后续网页和音视频任务自动复用。「移除本站 Cookie」可停止复用。Cookie 只随匹配的 HTTPS 请求发送，不会带到无关站点或跨站重定向目标。

音视频队列处理 B 站、YouTube、抖音、TikTok、微博、知乎、X 和小红书链接。桌面端按可用字幕优先、音频本地转录兜底的顺序处理。抖音、TikTok、微博和知乎会使用固定的站点 Referer，实际下载受站点响应和已安装的 yt-dlp 提取器影响。播客可提交单集或直链，提交 `.rss` 或 `.xml` 订阅源会导入其中第一集。

### 网页与浏览器扩展

公众号使用文章正文容器，小红书优先读取对应笔记的内嵌数据，只有网页元数据时标注预览。X 保留目标帖子的原始换行、条目和图片，长文沿用标题、正文和封面的专用提取规则。

切到「网页」标签，每行输入一个网页链接。桌面端获取 HTML，提取主要内容为文本笔记；从浏览器扩展提交时会自动携带当前 HTTPS 站点 Cookie，不需要手动导入。直接粘贴到桌面的任务可复用之前从扩展保存的本站 Cookie。抓取完成后，可从任务的「更多 → 整理 Markdown」修复被抓成纯文本的 Markdown 格式，再用内置本地文本模型去除明显的网页杂项，或在缺标题时补标题。模型不可用时也可保存格式修复结果。整理不改写正文、不重新下载图片，成功后另存为文本笔记。需要 `.md` 文件时再点「导出 Markdown」。网页任务不翻译、不总结。

[浏览器扩展](browser-capture/README.md)提交当前链接及当前 HTTPS 站点适用的 Cookie。网页抓取、正文提取、图片入库和音视频下载都由桌面端完成。扩展不读取或回填网页正文、HTML 或图片。桌面端仍可手动导入另行保存的 HTML。

## 界面语言

可在初次启动时或「设置 → 通用 → 外观 → 应用语言」选择。默认跟随系统。Linux 参考 `LC_ALL`、`LC_MESSAGES`、`LANG` 和 GNU `LANGUAGE`，Windows 使用操作系统语言设置。手动选择保存到共享设置项 `appLanguage`，不影响笔记语言、转录、用户内容、快捷键或 Agent 命令。

共享文案位于 `localizations/*.json`，语言名称及匹配规则沿用 `AppLanguage.swift`。桌面专用文案位于 `localizations/<locale>.json`，不能覆盖共享键。翻译在构建时嵌入，运行时不调用翻译服务。桌面新增机器辅助译文仍需母语审校。

修改本地化文案后，在 `getnotic-rs/` 运行：

```bash
python3 scripts/sync-localizations.py
python3 -m unittest discover -s scripts/tests
cargo test -p getnotic-i18n -p getnotic-core
```

CI 检查文案键、占位符、换行、键名、文字方向控制字符、源码覆盖和生成文件是否同步。生成的 Rust 目录也需提交。切换语言会重绘现有窗口并更新输入提示，不替换输入实体。从右往左的语言会镜像界面行，答案方向取决于内容，代码仍从左往右。界面段落在字形排版前处理 Unicode 换行，输入和富文本编辑器使用框架原生排版。

## Rust 模块

| Crate | 职责 |
| --- | --- |
| `getnotic-i18n` | 内嵌界面语言目录、语言匹配和格式化 |
| `getnotic-core` | 会议库格式、SQLite 搜索、设置和转录存储 |
| `getnotic-document-core` | Quiet.md 兼容的文档模型、DocxXML、编辑核心和资料库 |
| `getnotic-document-editor` | 适配 GetNotic 固定 GPUI 版本的 Quiet.md 编辑器 |
| `getnotic-audio` | 麦克风与系统音频采集、播放和波形 |
| `getnotic-speech` | sherpa-onnx 转录、语音活动检测和说话人分离 |
| `getnotic-engine` | 录制、实时转录和后台处理队列 |
| `getnotic-cli` | 只读 CLI 和 stdio MCP 服务 |
| `getnotic-app` | GPUI 桌面应用 |

文档编辑器架构和 Quiet.md 上游同步见[文档模块集成与同步](docs/document-editor-integration-plan.md)。默认在本机保存音频与转录；远程推理要求用户明确配置和选择提供商。
