# GetNotic for Linux and Windows

[简体中文](README.zh-CN.md)

A native Rust meeting transcription app built with [GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)
and [GPUI Kit](https://github.com/longbridge/gpui-kit). It records meetings, streams PCM audio to GetNotic
for real-time transcription, falls back to local speech models, and stores transcripts and summaries locally.

It is an **alpha**: the Windows build isn't code-signed yet, and some features depend on your Linux desktop.
The macOS compatibility path is available from the Rust/GPUI build but still needs hardware and permission
validation. Bug reports are welcome.

### GetNotic remote transcription

The Rust app has a built-in GetNotic WebSocket transcription backend for all
desktop targets. Set the server URL and store the JWT in the system credential
store before processing a meeting:

```text
GETNOTIC_TRANSCRIPTION_WS_URL=wss://your-host/ws/transcription
```

The token is never read from `settings.json` or written to logs. The pipeline
sends the recorded 16 kHz mono PCM track after recording, converts final
results to the normal local `Transcript` format, and continues through the
existing indexing and summary stages. Without a configured remote URL/token,
the on-device speech model remains the fallback.

Text notes, folders, recycle-bin entries and their UI metadata are stored in
`library.sqlite3` under the document library. The editor keeps its native block
model; DocxXML is an internal serialization in the database, not one file per
note. Images and crash-recovery copies remain in the library's file folders.

Text notes import Markdown (`.md`, `.markdown`, `.mark`), plain text (`.txt`),
and DocxXML (`.xml`) directly. The following formats are converted locally to
editable notes, with a 64 MiB limit per source file:

| Format | Extensions |
| --- | --- |
| Word | `.doc`, `.docx`, `.docm` |
| PowerPoint | `.ppt`, `.pps`, `.pot`, `.pptx`, `.pptm`, `.ppsx`, `.ppsm` |
| Excel | `.xls`, `.xlsx`, `.xlsm`, `.xlsb` |
| OpenDocument | `.odt`, `.ods`, `.odp` |
| Rich Text, EPUB, CSV | `.rtf`, `.epub`, `.csv` |
| PDF, including scanned pages with local OCR | `.pdf` |

Conversion does not preserve the original layout or embedded images. Native
text layers are used first. Pages without usable text are rendered locally with
the optional PDFium runtime and recognized with PP-OCRv6 Small; PDF pages and
recognized text are not uploaded. Both resources are downloaded explicitly
under Settings → Local Resources.

<p>
  <img src="docs/screenshots/linux-desktop-meetings.png" width="49%" alt="GetNotic Meetings on Linux">
  <img src="docs/screenshots/windows-desktop-today.png" width="49%" alt="GetNotic on Windows">
</p>

More screenshots of both apps are in [docs/screenshots](docs/screenshots).

## What works where

| Feature | Linux | Windows | Notes |
| --- | --- | --- | --- |
| Meetings: record mic + system audio | ✓ (PulseAudio/PipeWire monitor) | ✓ (WASAPI loopback) | No bot joins the call. Tracks are 16 kHz WAV files; meetings recorded on macOS (AAC `.m4a`) play and transcribe too. A recording cut short by a crash or power loss is closed at its last audio when GetNotic starts again, then processed as usual. |
| On-device transcription | ✓ | ✓ | sherpa-onnx: Qwen3-ASR 0.6B by default; Qwen3-ASR 1.7B, Nemotron 3.5 ASR 0.6B, Parakeet v3, SenseVoice, Whisper turbo and Whisper large-v3 optional. Qwen3-ASR 1.7B downloads about 2.4 GB; Whisper large-v3 uses substantially more memory. Nemotron uses the 560 ms streaming export for low-latency multilingual transcription. Speakers are separated with pyannote segmentation and TitaNet embeddings. |
| Notes, actions, decisions, day digest, project notes, follow-up drafts | ✓ | ✓ | The macOS prompts, run by the built-in llama.cpp server (Vulkan, experimental CUDA or CPU), Ollama, an OpenAI-compatible server you approve, or your own ChatGPT or Claude plan (see [Think providers](#think-providers)). Follow-ups are written only by a model on your computer, and GetNotic never sends them. |
| Keyword and meaning search | ✓ | ✓ | SQLite FTS5 plus EmbeddingGemma vectors, kept up to date in the background. |
| Manual meeting recording | ✓ | ✓ | Recording starts only when you choose Record. |
| System tray, launch at login | ✓ (StatusNotifierItem; GNOME needs the AppIndicator extension) | ✓ | |
| `getnotic-cli` + MCP for coding agents | ✓ | ✓ | Read-only, off until you allow it in Settings → Privacy & Data. |
| Signed automatic updates | ✓ (installed with `install.sh`, or run from the extracted folder) | ✓ (installed with the installer, or run from the extracted folder) | Checks GitHub daily; installs only when you choose Install and Relaunch. Package installs are told how to update with the package manager; other copies under `/usr`, `/opt` or Program Files are pointed at the download. On Windows, Installed apps (and winget) then shows the new version. |
| Live transcript preview while recording | ✓ | ✓ | Opt-in from the live meeting view. Each track is transcribed in 4–12 s chunks cut at a pause, as Me and Remote speaker; the full transcript replaces it after the meeting. |
| Import recordings and merge meetings | ✓ | ✓ | Import an audio or video file from the Meetings header or by dropping it on the list: MP3/MPEG/MPGA, M4A/AAC, MP4/MOV, WAV, AIFF, CAF, FLAC, Ogg Vorbis and MKV (not Opus/WebM). The import dialog supports audio and video selection, drag-and-drop, and the same local processing flow. Every audio track is mixed into the meeting's `system.wav`. Ctrl-click or Shift-click meetings to merge them into one timeline, with Undo. A Mac reads the WAV tracks these write. |

## Think providers

### NVIDIA CUDA (experimental)

The Rust app pins llama.cpp [`b12441`](https://github.com/ggml-org/llama.cpp/releases/tag/b12441)
on every platform, including each archive's size and SHA-256 digest. Existing
model files are reused; the new runtime installs in its own versioned folder.

Settings → Models → llama.cpp offers **CUDA (experimental)** on Linux x86_64 and
transcription and speaker separation still use their separate CPU engines.

Setup picks one of two pinned llama.cpp CUDA builds from the driver's CUDA
version and each GPU's compute capability (read with `nvidia-smi`):

| Build | Prebuilt kernels | Other GPUs (compiled from PTX) |
| --- | --- | --- |
| CUDA 13.5 | RTX 30, 40 and 50, and GB300 (compute capability 8.6, 8.9, 10.3, 12.x) on a CUDA 13.0+ driver (R580+) | Turing, A100, H100 and newer with a CUDA 13.5+ driver |
| CUDA 12.8 (Linux) / 12.4 (Windows) | RTX 30 and 40 on a CUDA 12.0+ driver (R525+) | Maxwell, Pascal, Volta, Turing and newer with a CUDA 12.8 / 12.4+ driver |

[NVIDIA's minor-version compatibility](https://docs.nvidia.com/deploy/cuda-compatibility/minor-version-compatibility.html)
lets a driver run prebuilt kernels from any toolkit of its CUDA major version,
but it compiles PTX only from a toolkit no newer than itself. So a Turing GPU
on an R580 driver gets the CUDA 12 build, and a GTX 10-series GPU works with a
CUDA 12.8 (Linux) or 12.4 (Windows) driver. GetNotic takes the newest build
that every NVIDIA GPU in the PC can run; without `nvidia-smi` it takes one whose
PTX the driver can compile. `GETNOTIC_CUDA_RUNTIME=13.5`, `12.8` or `12.4` forces
a build for troubleshooting. Actual device detection and model offload must
still succeed. Kepler and older GPUs, and drivers older than CUDA 12.0, can keep
using Vulkan or CPU. **Automatic** continues to select Vulkan or CPU; CUDA
remains opt-in pending broader hardware validation and performance comparisons.

GetNotic first tries compatible system CUDA libraries. If the CUDA backend cannot
use them, it downloads the pinned CUDA runtime, cuBLAS and cuBLASLt libraries into
its own runtime folder. You do not need the CUDA compiler or full toolkit. A fresh
download is at most about 647 MB (CUDA 13.5) or 794 MB (CUDA 12.8) on Linux, and
630 MB (CUDA 13.5) or 712 MB (CUDA 12.4) on Windows. Reusing system libraries
reduces that to the server archive: about 203–204 MB for CUDA 13.5, 200 MB for
CUDA 12.8 and 320 MB for CUDA 12.4, excluding models. Settings estimates the CUDA
13.5 size until setup has picked a build. Downloads are verified and an
incomplete setup does not count as installed.

Changing the backend lets in-flight requests finish; models switch when next
loaded. Selecting CUDA does not stop the built-in models: they keep using the
Vulkan or CPU runtime Automatic would choose until CUDA setup succeeds, and no
background role starts a CUDA download. Download under Settings → Models →
llama.cpp prepares CUDA. If setup downloads everything but the final GPU check
fails, for example because another app has filled GPU memory, the verified files
are kept, Settings shows "Not ready · CUDA", and **Check again** repeats only the
check. Once CUDA is set up, explicit CUDA reports a startup error if it cannot
accelerate the model, rather than silently labeling a CPU run as CUDA. Choose
Automatic, Vulkan or CPU to recover. **Check again** stays available for CUDA so
it can retry detection and repair missing system libraries without reinstalling
the server. Transient GPU failures
preserve installed files. Device probes are cached for the session, and healthy
helpers are reused before probing. Model Storage lists runtime folders even
after switching backends.

The NVIDIA hardware results below predate the `b12441` upgrade; they do not
establish hardware validation of this new build.

For native NVIDIA validation, run the ignored runtime test with
`GETNOTIC_E2E_BACKEND=cuda` and a separate `GETNOTIC_E2E_ROOT`, and run the
test checks actual model offload as well as text generation and embeddings.
RTX 5060 Ti and RTX 5090 GPUs under Ubuntu 24.04. The RTX 5090 additionally passed
bundled libraries, system-library reuse and in-place repair on a CUDA 13.2 driver.
p50/p95 of 180/210 ms for CUDA versus 218/346 ms for Vulkan, including the
160 ms debounce. Both produced 57/60 suggestions; this is one synthetic model
workload, not a general performance guarantee. Native Windows CUDA passed the
runtime test on an NVIDIA L4 under Windows Server 2022 with both the CUDA 13.4
and 12.4 builds, and the CUDA 12.8 build passed on a Pascal Titan Xp with a CUDA
12.8 driver. With `llama-bench`, CUDA read a 4,096-token prompt into the default
Qwen3.5 4B model 44% faster than Vulkan on an RTX 3060 (Linux) and 32% faster on
the L4 (Windows); generation speed was within 9%. On GPUs without prebuilt CUDA
kernels (Maxwell to Turing, A100, H100), the first CUDA reply after setup took
1–3 minutes in testing while the driver compiled them; later starts reuse its
cache. See the
Hardware validation details are maintained with the release notes.

### Other Think providers

Think (notes, digests and Compose) runs on the built-in model by default. On a PC without a
supported GPU, local models are slow, so Settings → Models → Connections also offers:

- **OpenAI-compatible server**: any `/v1` URL, such as OpenRouter, OpenAI, Cerebras, LM Studio or
  llama-server. With OpenRouter, **Provider data use** keeps every request on private endpoints
  (providers that do not collect inference data) unless you choose to follow your OpenRouter
  privacy settings. A URL on `api.anthropic.com` uses Anthropic's Messages API, with structured
  output, effort control and prompt caching for the system prompt and transcript.
- **Ollama**, on this PC or another one.
- **ChatGPT plan**: **Continue with ChatGPT** signs in through your browser (OpenAI's Sign in with
  ChatGPT) and returns to GetNotic on `127.0.0.1`. Requests go to OpenAI's Responses API and count
  toward your plan. The sign-in is kept only in the system credential
  store; on a Linux desktop without a Secret Service (GNOME Keyring, KWallet) it cannot be used.
- **Claude plan**: runs the Claude Code you installed and signed in to yourself (`claude` on PATH,
  in `~/.local/bin`, or npm's `claude.cmd` on Windows), with its tools, MCP servers, settings and
  session history turned off. GetNotic never sees your Claude credentials.

Choosing a remote server or ChatGPT/Claude plan selects that provider for the relevant feature;
the selected plan may receive the feature's context.
Global Ask defaults to the text model selected for meetings. Its composer lets you temporarily
choose another model from that provider and a reasoning level; it reuses the configured provider
connection.

Knowledge Graph and Global Ask index only local text notes and audio notes (their notes,
transcripts, and summaries). Both Ask retrieval modes exclude legacy Wiki pages and screen
memory. Document saves, renames, imports, trash, and restores invalidate the projection;
keyword sources and graph links are replaced together, so a failed rebuild cannot expose
half an index. Ask waits for a current index before searching.

When semantic search is enabled and its local model is already installed, Ask combines keyword
and meaning matches. It downloads nothing for this feature and falls back to keyword search if
the embedding model is unavailable. Initial embedding time depends on library size and hardware;
unchanged notes reuse their vectors. Answer generation still uses the provider selected above.
Graph loading, filtering, and layout run in the background. Communities over 240 nodes use a
bounded layout; their relationships remain available. The unlinked-note toggle applies at every
detail level.

## Install

Download the archive for your platform from [GitHub Releases](https://github.com/chinaxxren/getnotic-rs/releases).
Releases attach the Linux and Windows packages next to macOS ZIPs for Apple Silicon and Intel, under the same version. If the latest
release has none yet, use a CI run's artifacts (`getnotic-linux-x86_64`, `getnotic-windows-x86_64`) or
[build from source](#build-from-source):

- **macOS**: download the ZIP for Apple Silicon (`arm64`) or Intel (`x86_64`), extract it, and move
  `GetNotic.app` to Applications. If Gatekeeper blocks the first launch, Control-click the app, choose
  **Open**, and confirm. If needed, use **System Settings → Privacy & Security → Open Anyway**.
- **Linux** (x86_64): extract `GetNotic-<version>-linux-x86_64.tar.gz` and run `./install.sh`. It installs
  `getnotic` and `getnotic-cli` into `~/.local/bin` and adds GetNotic to your applications menu.
  Runtime needs: a Vulkan or OpenGL driver (Mesa is fine), PulseAudio or PipeWire for system audio, and
  for the built-in models the GCC OpenMP runtime (`libgomp1` on Debian and Ubuntu, `libgomp` on Fedora and Arch).
  The same release has packages that install into `/usr/bin` with their dependencies:
  `GetNotic-<version>-linux-amd64.deb` (Debian, Ubuntu: `sudo apt install ./GetNotic-…deb`),
  `GetNotic-<version>-linux-x86_64.rpm` (Fedora, openSUSE: `sudo dnf install ./GetNotic-…rpm`) and
  `GetNotic-<version>-linux-x86_64.pkg.tar.zst` (Arch: `sudo pacman -U ./GetNotic-…zst`). Installing the
  `.deb`, or the `.rpm` on Fedora, also adds the GetNotic repository at `pkg.getnotic.com`, so
  `sudo apt upgrade` or `sudo dnf upgrade` brings later versions. The Arch package comes from no repository,
  so when a newer version is out GetNotic asks you to download the new package and install it the same way.
- **Windows** 10/11 (x64): run `GetNotic-<version>-windows-x86_64-setup.exe`. It installs for your user into
  `%LOCALAPPDATA%\Programs\GetNotic` without administrator rights, adds a Start menu shortcut (which also
  lets notifications show GetNotic's name) and an Installed apps entry; uninstalling keeps your library. Or
  extract the portable `GetNotic-<version>-windows-x86_64.zip` anywhere and run `getnotic.exe`. Neither is
  code-signed yet, so SmartScreen may ask you to confirm.

### Omarchy and other Hyprland desktops

[Omarchy](https://omarchy.org) already has everything GetNotic uses on Wayland: `grim` for screen context,
PipeWire for meeting audio and the Hyprland desktop portal.

On Omarchy and other Arch-based systems, install the release's Arch package. pacman manages it and installs
its dependencies:

```bash
v=$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/stevyhacker/GetNotic/releases/latest); v=${v##*/v}
curl -fLO "https://github.com/stevyhacker/GetNotic/releases/download/v$v/GetNotic-$v-linux-x86_64.pkg.tar.zst"
sudo pacman -U "./GetNotic-$v-linux-x86_64.pkg.tar.zst"
```

The first line looks up the latest version. Download the file before `pacman -U`: given a URL, pacman also
asks for a signature file, which releases don't have. When a newer version is out, GetNotic tells you; run the
same commands again. An AUR package, `getnotic-bin`, is on its way. Once it is published,
`yay -S getnotic-bin` replaces this package and `yay -Syu` keeps it up to date. You can also use `./install.sh`
from the `.tar.gz` (see above), which installs into `~/.local/bin` and lets GetNotic update itself.

Either way, GetNotic is in the app launcher and its tray icon appears in Omarchy's bar. The welcome window, the
the dictation pill floats above your windows instead of being tiled.

Hyprland has no settings screen for other apps' shortcuts, so bind GetNotic's commands in
`~/.config/hypr/bindings.lua` (these keys are free in Omarchy's defaults):

```lua
-- Press to start dictating, press again to insert the text where you are typing.
```

After `./install.sh`, write `~/.local/bin/getnotic` instead of `getnotic`, because Hyprland may not have
`~/.local/bin` on its PATH. On Hyprland without Omarchy, the same commands go in `hyprland.conf`, for example
works in the practice editor in Settings only.

### Updates

With **Check for updates automatically** on (Settings → General → Updates; on for new installs), GetNotic
reads the latest release's update feed from GitHub when it starts and once a day. **Check for Updates…**
checks at any time. Like the macOS app, it never installs on its own: when a newer version is out, Settings
and the tray menu offer **Install and Relaunch**, and a notification says so once. `getnotic install-update`
does the same from a terminal.

`getnotic --version` and `getnotic-cli --version` print the installed version. On Windows the app has no
console window, so use `getnotic-cli --version` or pipe the app's output: `getnotic.exe --version | Write-Output`.

Installing downloads the archive and checks its size, SHA-256 and Ed25519 signature (the macOS app's
Sparkle key) before unpacking anything. It then replaces `getnotic` and `getnotic-cli` where they are
(Linux: `~/.local/bin`, refreshing the applications-menu entry and icons that `install.sh` added; Windows:
the extracted folder, and the copy `getnotic-cli install-skill` made), stops the local model servers and Agent
Mode, and starts the new version. On Windows a running `getnotic-cli` (an agent's MCP server) keeps working;
its old file is removed on a later start. Your library is never touched.

When GetNotic cannot replace its own files, it says how to update instead. It asks the package database
which package installed it (`pacman -Qo`, `dpkg-query -S`, `rpm -qf`). A package from a repository, such as
an AUR package, or a `.deb` or `.rpm` that added the GetNotic repository (below), updates with your package
manager (for example `yay -Syu` or `sudo apt upgrade`). The release's Arch package, and a `.deb` or `.rpm`
installed before the repository existed, have no repository, so Settings shows the command that installs the
downloaded package (for example `sudo pacman -U ./GetNotic-<version>-linux-x86_64.pkg.tar.zst`) next to
**Download**. Other copies
(`/usr`, `/opt`, Program Files, a folder you cannot write) get the download from GitHub. Debug builds never
update.

The `.deb` and `.rpm` update with your package manager, from the GetNotic repository they add:
`/etc/apt/sources.list.d/getnotic.sources` with its key in `/usr/share/keyrings`, or
`/etc/yum.repos.d/getnotic.repo` with its key in `/etc/pki/rpm-gpg`. apt and dnf check the repository's
signature and each package's. Your edits to those files survive upgrades; add `Enabled: no` or set
`enabled=0` to stop updates from it. The repository has the newest three stable versions, never pre-releases.
openSUSE's zypper doesn't read `/etc/yum.repos.d`, so there the `.rpm` is told about updates like the Arch
package.

On first launch GetNotic asks you to choose Chinese or English and offers a microphone and system-audio
check. Choose and download transcription, summary, and semantic-search models later in Settings → Models.
Settings → Storage also shows the size of the app's temporary update files. **Clear update cache** removes these files while the updater is idle. The next install downloads the update again if needed.

Your library lives in `~/.local/share/GetNotic` on Linux and `%LOCALAPPDATA%\GetNotic` on Windows.
Set `GETNOTIC_STORAGE_ROOT` or pass `--getnotic-storage-root <dir>` to use another folder. Logs are in
the library's `logs` folder.

## Shared live WebSocket transcription and translation

Official and local recording use the same Rust WebSocket client, PCM chunker,
`transcription` event parser, speaker-turn reducer, `LivePreview` rendering and transcript
persistence. Endpoint setup selects the URL and credentials: the configured official
endpoint, or a Rust service bound to `127.0.0.1` on an ephemeral port. The local service
requires a per-recording bearer token, rejects browser origins, and lives only for that
recording (including reconnects). It does not create an official meeting or upload notes.
No Python server or local-only client protocol is used.

The shared client sends 120 ms frames of 16 kHz mono `pcm_s16le` and the existing
`start`, `pause`, `resume`, and `stop` commands. The local service returns `started`,
`resumed`, `transcription`, and `stopped`; translated `transcription` messages carry
`translation_status: "translation"` and the original `utterance_id`. It also implements
the client's authenticated `/ws/stop` HTTP fallback. Both providers follow the same
pause/resume and stop path. The common capture mixer combines microphone and system
sound before streaming; the local recognizer currently labels the mixed stream as one
unknown speaker, rather than inferring microphone/system identity from separate WAVs.

The desktop app checks the operating system's network status and path about
once a second, including when no recording is active. The main window and
recording HUD display network changes, disconnection, and recovery. Existing
HTTP requests for official APIs, web pages, remote inference, model downloads,
and update feeds also report connection failures, timeouts, and successful
responses that take at least three seconds to return headers.

While recording in Official mode, a Ping on the existing transcription
WebSocket every five seconds checks for slow or missing replies. Local
recording continues, and a closed transcription session requires a new
connection.

The remote live option uses Deepgram Nova-3 over a secure WebSocket. In Settings
→ Models → Live transcription model → Remote, save a Deepgram API key before
recording. Groq is also available under Remote. It sends roughly four-second
WAV clips during recording and publishes the results on the same local WebSocket.
Deepgram and Groq leave live translation to the selected on-device text model.
Neither service receives stored audio for batch transcription or retry.

**Confucius4-R2T2 · llama.cpp** is available under Settings → Models → Live
transcription model → Local on platforms with a bundled llama.cpp runtime.
Select it and click **Download** to install the quantized GGUF model and its
multimodal projector. It uses the existing llama.cpp runtime; no Python, uv,
or MLX environment is installed. Recording stays local. File transcription
and recovery still use the selected offline ASR model.

When the local batch transcriber runs, it can group voices within each track
using the installed speaker model. Microphone input alone never identifies a voice as yours.

Choose and install a local transcription model before recording. The ASR worker loads
and pins it at session start, including pauses; it prepares language-specific recognizers
before the first chunk. Native streaming models (currently Nemotron Streaming) keep one
decoder stream, publish provisional `temp` updates, and commit `text` at an endpoint or
pause/stop. Provisional and final messages keep the same utterance ID. Offline models
(including Qwen3-ASR and Whisper) start checking for quiet cuts after 2 seconds and
start decoding by 6 seconds of buffered audio; they do not
re-decode the entire recording on every frame. The pinned sherpa runtime still uses CPU;
this change does not enable or claim a validated GPU ASR speedup.

Local live translation and downloaded notes use the local text model selected in
Settings → Models. The same model can also generate local summaries. A remote
summary provider does not change where translation runs. Official recordings
continue to receive translations from the official WebSocket.

To verify live Chinese–English translation with synthetic speech recognition
and the actual text model, use an isolated test library with Qwen3.5 4B and the
managed llama.cpp runtime:

```bash
GETNOTIC_MT_TEST_ROOT=/path/to/test-library GETNOTIC_PORT_OFFSET=1000 \
cargo test -p getnotic-engine installed_text_model_translates_both_directions_over_the_shared_socket -- --ignored --nocapture
```

Committed text and pending translations are saved in SQLite. When the model is
missing or translation has not caught up by stop, the durable queue retains the
remaining work for retry.

Audio buffering is bounded to 30 seconds by sample count. Pause/stop controls retain
ordering and cannot be rejected by a full audio queue. Audio overflow fails the live
session explicitly, leaving the recorded WAV for batch recovery. The shared client's
60-second stop-confirmation limit remains. Completed local transcripts are independent
of the 400-line preview limit. Recovery stays with the recording's local ASR model even
if the current provider changes. Temporary audio is removed after a successful complete
transcript when audio retention is disabled.

Numeric logs report shared-client first-visible and first-committed callback latency,
server ASR time and real-time factor, recent ASR-call p95, and peak queued audio seconds.
These metrics contain no transcript text or audio.

Deterministic socket replay tests exercise overload, partial/final revisions,
pause/resume, cancellation and SQLite restart checkpoints. To measure an
installed ASR model with an explicitly supplied speech WAV through the same socket/client:

```sh
GETNOTIC_REPLAY_ROOT=/path/to/model-library \
GETNOTIC_REPLAY_MODEL=nemotron-3.5-asr-0.6b \
GETNOTIC_REPLAY_WAV=/path/to/fixture.wav RUST_LOG=info \
cargo test -p getnotic-engine --release replay_installed_model_over_websocket -- --ignored --nocapture
```

Use a model ID from Settings → Models. This opt-in replay reads model files and the given
fixture, sends 120 ms frames at real-time pace, and stores no meeting. It measures ASR and
transport, not real translation quality/performance. Mock-decoder tests do not establish
model speed or recognition quality. The existing speech `evaluate` example can measure
accuracy against a labeled fixture.

On Apple Silicon, **Cohere Transcribe 2 Nano** is available under Local Resources
→ Transcription models. The Q4_K_M download is about 335 MB. The app bundles
the transcribe.cpp CPU backend for file and chunked live transcription.

## Build from source

### Server environments

Settings → General → Server environment offers Test, Local and Production.
Production is the default, including for existing settings that have no environment selection.
The addresses are `server.base_url_test`, `server.base_url_local` and
`server.base_url_prod` in `config.toml`. Selecting a different environment saves
settings and text notes and automatically restarts the app. Stop recording before switching.
HTTP and transcription WebSocket connections use the same environment after restart.

macOS releases are distributed as separate Apple Silicon (`arm64`) and Intel (`x86_64`) DMG files.

Sign-in is stored separately per service address. Older sign-ins and official-note
cache entries have no service address, so they are not reused across environments.
Sign in again to load official notes. Local notes and recordings are preserved.
The configured test address uses HTTP without TLS. Use test data with this endpoint.
Legacy `base_url` or `websocket_url` values and `GETNOTIC_SERVER_URL` or
`GETNOTIC_TRANSCRIPTION_WS_URL` overrides keep priority and disable the switch.

Requires Rust 1.99.1 (pinned in `rust-toolchain.toml`), CMake and a C++17 compiler.
```bash
# Ubuntu/Debian build dependencies
sudo apt-get install -y libxkbcommon-x11-dev libwayland-dev libvulkan1 libfontconfig-dev \
  libasound2-dev libxcb1-dev libx11-xcb-dev libssl-dev pkg-config clang

cargo run -p getnotic-app            # the app (binary: getnotic)
cargo run -p getnotic-cli -- list    # the CLI
cargo test --workspace
scripts/package.sh                   # release archive in dist/
```

On Windows, install Rust 1.99.1 (the pinned toolchain), Visual Studio 2022 Build Tools (C++ workload
and Windows 11 SDK), CMake, and Inno Setup 6. To build only the Windows installer, run PowerShell
from this directory:

```powershell
.\scripts\package-windows.ps1
```

If PowerShell blocks the script because of the execution policy, run it with a process-scoped
bypass instead. This does not change the system execution policy:

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\package-windows.ps1
```

The script builds the app and CLI, stages the required runtime and license files, and creates
`dist\GetNotic-<version>-windows-x86_64-setup.exe`. It does not create a ZIP or publish a release.
Set `VC_REDIST_DIR` if the Visual C++ runtime cannot be located automatically, or `ISCC` if Inno
Setup is installed outside its standard locations. Note that the repository's macOS test fixtures
contain file names Windows cannot create; check out only `getnotic-rs/` there (see
`.github/workflows/linux-windows.yml`).

To check the whole pipeline without the UI (downloads the default models, transcribes, writes notes,
then writes the transcript and notes):

```bash
cargo run -p getnotic-engine --example process_meeting -- <library> mic.wav system.wav \
  --prepare
```

## Local link downloads

In Feature menu → **Web Notes**, click **Add downloads**, keep **Audio and video** selected, and paste one
HTTP(S) video or audio link per line. Click **Download** to start the queue or
add to it. Invalid lines stay in the dialog's draft for correction. The list shows
each title, status, and time. Use **More actions → Download details** for the full
link, translation language, failure details, and retry options. One task runs at
a time, and a failed task does not block the next link. Cancel tasks from **More actions**;
removing a row or clearing finished rows does not delete notes or exported video.
For audio and video transfers the percentage applies to the current media stream,
not the entire workflow or a later conversion or transcription stage. Successes,
failures and cancellations remain in the local download history. Unfinished
tasks reappear as interrupted after restarting and require an explicit retry.
Local Notes → **Link Download** opens the same page. Official Notes keeps its
existing **Upload File** workflow. The page downloads
usable subtitles first (preferred language, manual before automatic), falling
back to audio and local transcription. It never calls the official import API.
Usable captions create a note immediately. Audio without captions is staged outside
the note library until transcription produces text. You can retry from the staged
audio without downloading it again; removing the task deletes its staged audio.
The page also offers an explicit **Save video…**
action in the row's **More actions** menu after creating the note, without overwriting an existing file.

Use **Install and continue** when a link needs a missing tool. On macOS,
Windows and Linux (x86-64 or ARM64), the app downloads pinned `yt-dlp`,
FFmpeg + `ffprobe`, or Deno releases from GitHub, checks their size and SHA-256,
then verifies they can run before activation under `runtimes/link-download` in
the library. Other public imports waiting for that tool are queued again.
No system PATH change, bundled binaries, or automatic updates.
Existing system tools still work, including tools installed in Homebrew's default
directories on macOS. FFmpeg is only needed for audio extraction or video export;
Deno is only offered when the downloader reports a missing JavaScript runtime.
If audio needs local transcription and models are missing, download them on the
page and retry on the saved audio. No model is needed to import subtitles.

After either subtitle import or audio transcription,
the page wakes the existing durable processing queue: automatic summaries follow
`auto_summarize`. Set the local translation language in **Add downloads**; the
default is Simplified Chinese, and **Do not translate** opts out for that batch.
The selection survives retries and restarts. Older downloads without a saved selection
can still use the translation preferences stored by older versions.
The actual subtitle language is used as the source (older imports fall back
to the transcription language/auto-detection), not the microphone language picker.
Same-language captions are not translated again. The selected local text model generates the
summary before translating the full transcript when both are enabled. The same selector
is available with a remote summary provider selected. Missing local text models leave the job
waiting for models; automatic continuation neither downloads them nor uses a remote
provider. Pending work survives restart. For an older downloaded note, **Generate
summary / Retry** also prepares any missing translation tasks without downloading the
video again.

Media links submitted directly from **Add downloads** first run without cookies.
Extension-submitted web and media links include cookies for the current HTTPS site
using the temporary access granted to the active tab; those cookies are saved per
hostname and reused. After a login/access failure, a direct media link submitted from **Add
downloads** may retry once using the system default browser's recent profile while
the download page remains open. Extension-submitted media links and later retries
without a current grant can authorize browser-profile fallback from the failure
details.
Supported handlers are Chrome, Chromium, Edge, Brave, Firefox and
Safari (macOS). Chromium uses `Local State`; Firefox uses session activity, not
profile-folder modification times. Safari uses cookie-store activity as a heuristic.
Unsupported handlers or ambiguous profiles
report an error. Browser encryption, OS permissions and site restrictions can
still prevent cookie access. Permission lasts only for that link on the download
page. Leaving the page cancels acquisition using browser authorization and clears
all such authorizations. Public downloads continue while the app stays open.
For troubleshooting, search the library's `logs/getnotic.log` for
`getnotic_engine::link_download`. Each run has a `run_id` that ties together
the failed stage, subprocess outcome, and browser sign-in retries. The log stores
known error indicators such as `http_403` or `cookie_decryption`, not raw helper output.
User yt-dlp configuration and plugins are disabled. Playlists and live streams
are not supported. An explicit `.rss` or `.xml` podcast URL imports the first
episode listed by the feed. Individual episode and direct audio links also use
the media queue. Keep yt-dlp current as websites change.

Media links from Bilibili, YouTube, Douyin, TikTok, Weibo, Zhihu, X and
Xiaohongshu use the desktop yt-dlp and local transcription pipeline. The queue
tries available subtitles before downloading audio for transcription.
Douyin, TikTok, Weibo and Zhihu use fixed platform referers when calling yt-dlp.
Availability depends on the installed extractor and the site's response.

When a capture is submitted by the browser extension, the user click grants temporary
`activeTab` access for the current page; the extension reads that HTTPS site's applicable
cookies and sends them with the URL to the desktop app without a separate site prompt.
GetNotic validates and stores one current cookie set per hostname in the system credential
store. Later media and web tasks reuse it. Use **More → Remove site cookies** to stop
reuse. The extension never sends page HTML or article contents.

### Web pages

Select **Web page** in the same dialog and paste one link per line. Web tasks from the
browser extension automatically submit the active HTTPS site's cookies using the
temporary access granted to the active tab. URLs pasted directly into the desktop app can reuse cookies
previously saved by an extension capture. Cookies accompany HTML requests only to the
original HTTPS origin. The main content becomes a text note;
its task menu opens the note, exports Markdown, or runs **Organize Markdown**
to repair recognizable Markdown syntax captured as plain text. The built-in local
text model removes obvious page clutter and can fill a missing title. If the model
is unavailable, formatting repairs can still be saved. Results go into a separate
note without redownloading images. Export Markdown to write the result to a file.
Web tasks do not translate or summarize.

The desktop extractor selects the WeChat article container, preserves X post
line breaks and images, and reads Xiaohongshu's embedded data for the requested
note. Xiaohongshu metadata-only results are labeled as previews.

The optional [browser extension](browser-capture/README.md) submits the current URL
and cookies matching that HTTPS site. The desktop app performs the
network request, extracts the article and stores downloaded images as local assets.
The extension does not read or submit HTML, article text or image data. The desktop
app can still import a separately saved HTML file.

## Interface languages

Choose **App language** in Settings → General → Appearance, or during setup.
Windows and Linux offer the same 24 interface languages as macOS, including
Serbian Latin, both Chinese scripts, Arabic, Egyptian Arabic and Urdu. The default
is **Follow System**. Linux honors `LC_ALL`, `LC_MESSAGES`, `LANG` and the GNU
`LANGUAGE` preference list; Windows uses its OS language preferences. An explicit
choice is saved as `appLanguage` in the shared settings format. The notes language,
transcription, user content, shortcuts and agent commands stay independent.

Shared copy comes from `localizations/*.json` and the
language names/matching rules follow `AppLanguage.swift`. Desktop-specific copy is
in `localizations/<locale>.json`; it must not override a shared key. Translations
are embedded at build time. There is no translation service at runtime. The new
desktop-only translations are machine-assisted and need native-speaker review,
particularly longer help text and regional wording.

After changing either catalog, run these from `getnotic-rs/`:

```bash
python3 scripts/sync-localizations.py
python3 -m unittest discover -s scripts/tests
cargo test -p getnotic-i18n -p getnotic-core
```

CI checks every locale's keys, placeholders and line breaks, keyboard names,
embedded direction controls, source-key coverage and generated-file freshness. Commit the generated
Rust catalog too: Windows builds use an archive without the macOS source tree.
Language changes redraw open windows and update input hints without replacing
the input entities. Interface rows mirror for right-to-left languages; text
answers choose alignment from their content and code stays left-to-right.
Plain interface paragraphs use Unicode line breaks before shaping each display
line. This avoids the pinned GPUI renderer's glyph-order wrapping problem with
Arabic and Urdu and keeps Indic graphemes intact. Inputs and rich-text editors
continue to use the framework's native renderer.

## Crates

```text
crates/
├── getnotic-i18n      Embedded shared interface catalogs, language matching and formatting
├── getnotic-core      Meeting library format, SQLite search, settings and transcript storage
├── getnotic-document-core    Quiet.md-compatible document model, DocxXML, editing core and library
├── getnotic-document-editor  Quiet.md editor adapted to GetNotic's pinned GPUI stack
├── getnotic-audio     Microphone + system audio capture, playback, waveforms
├── getnotic-speech    sherpa-onnx transcription, voice activity detection, speaker separation
├── getnotic-engine    Background work: recording, real-time transcript and processing queue,
├── getnotic-cli       Read-only CLI and stdio MCP server
└── getnotic-app       The GPUI app
```

The document editor's architecture and Quiet.md upstream sync workflow are documented in
[Document module integration and sync](docs/document-editor-integration-plan.md).

The application keeps meeting audio and transcripts local by default. Remote inference requires an explicit
provider configuration and selection.
