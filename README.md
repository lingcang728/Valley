<h1 align="center"><img src="app/public/valley-icon-1024.png" width="42" alt="" align="center"> 山谷 Valley</h1>

<p align="center">
  <strong>Windows 本地中文语音输入</strong><br>
  在输入框里按一次 <kbd>左 Ctrl</kbd> + <kbd>左 Alt</kbd> 开始说话，再按一次，文字就写回光标处。
</p>

<p align="center">
  <a href="docs/media/valley.mp4?raw=true">
    <picture>
      <source media="(prefers-reduced-motion: reduce)" srcset="docs/media/hotkeys.png">
      <img width="864" src="docs/media/valley.gif" alt="山谷界面实录：左右翻动听写卡片，看麦克风电平起伏，切换深浅色外观与听写模式。">
    </picture>
  </a><br>
  <a href="docs/media/valley.mp4?raw=true">完整演示 · 20 秒 MP4</a>　·　<a href="#从源码安装">从源码安装</a>　·　<a href="docs/runtime.md">运行库与模型</a>　·　<a href="docs/privacy.md">隐私说明</a><br>
  <sub>前端操作实录，使用合成电平、示例词条和内置胶囊预览。未演示真实识别或 Windows 回填。</sub>
</p>

**只想听写？装一个模型就够。** 山谷用 **Cohere Transcribe 2.0** 在本机识别中文。想处理说到一半的改口，或选中一段话让它换个说法，再装 **Qwen3.5-4B**。本地听写和整理都能离线使用，无需 API Key。

> 当前提供源码，需要 **Windows 10/11 x64 和支持 CUDA 12 的 NVIDIA 显卡**。仓库不含安装包、推理运行库或模型权重。

## 从记事本试第一句

[装好山谷](#从源码安装)后，在「听写」里选择「忠实听写」，再到记事本里点一下空白文档。用快捷键开始和结束，也可以切到「按住说话」，松手就结束。

<p align="center">
  <img src="docs/media/capsule.gif" alt="录音胶囊预览：中间是波形，左边取消，右边完成。录音结束后切到自然整理中。"><br>
  <sub>录音时按住波纹可以拖动，按 Esc 取消。</sub>
</p>

<p align="center">
  <a href="docs/media/hotkeys.png"><img src="docs/media/hotkeys.png" width="48%" alt="浅色快捷键卡片，展示录音键、粘贴键和悬浮球开关。"></a>
  <a href="docs/media/microphone.png"><img src="docs/media/microphone.png" width="48%" alt="麦克风卡片显示输入电平、设备选择和轻声测试入口。"></a>
</p>

- **想用鼠标操作？** 快速左右或上下晃动鼠标三个来回，点悬浮球开始，再点完成。右键取消。
- **习惯小声说话？** 点「轻声测试」，先安静 2 秒，再照平时的音量说 4 秒。它测的是声音高出底噪多少，不是识别准确率。

中途切走窗口，或山谷没法确认原输入框时，可以在结果条里展开、复制。录音设备意外断开时，山谷会尽量保留已识别的部分，供你检查，不自动写回。要再粘贴上一条，按 <kbd>左 Ctrl</kbd> + <kbd>右 Shift</kbd> + <kbd>V</kbd>。

## 把 git hub 写成 GitHub

在「词典 → 试一句」输入 `请把 type script 的示例和 mark down 文档发到 git hub。`，就能预览三处替换，不需要录音。

![深色词典预览：type script、mark down 和 git hub 被标为 TypeScript、Markdown 和 GitHub](docs/media/dictionary.png)

- **自己的名字、项目名**：在「学词」添加标准写法，也可以把常被听成的写法填进去。
- **改过的词自动记住**：写入后在同一输入框里纠正听错的词。在两次听写中改成同一个读音或拼写相近的英文专名，符合条件才会自动收入。中文和有歧义的改动由你确认。
- **英文近音纠正**：默认关闭。打开后会尝试把 `type skript` 这样的近音写法改成词典中的 `TypeScript`。在「试一句」里，近音纠正标成琥珀色，明确的别名标成绿色。

## 哪些话要整理，由你选

| 模式 | 怎么处理 | 需要什么 |
| :--- | :--- | :--- |
| 忠实听写 | 保留原话，去掉部分口头语和重复，整理标点，套用词典。 | 本机 Cohere |
| 自然整理 | 处理改口和断句。可从当前窗口标题和可见文字提取候选术语，不截屏。 | 本机 Cohere + Qwen |
| 深度润色 | 把转写和相关词典候选交给你指定的文本 API，音频不发给它。 | 本机 Cohere + 兼容 Chat Completions 的服务 |

**想改的是已经写好的文字？** 在可编辑的输入框里选中文字，停留一秒，点「改写」，说「精简成一句话」或「翻译成英文」。改写由本地 Qwen 完成。不能核实选区的编辑器不会显示改写球。

**想知道哪个环节改了你的话？** 在「听写 → 诊断」点「只看下一条」，切到记事本说一句，再回来看识别原文、规则与词典处理结果、最终结果。只支持前两种模式，离开卡片或开启满两分钟即清除。

<p align="center">
  <a href="docs/media/local.png"><img src="docs/media/local.png" width="48%" alt="深色听写页的自然整理模式，显示本地识别和整理模型。"></a>
  <a href="docs/media/comparison.png"><img src="docs/media/comparison.png" width="48%" alt="诊断卡片初始状态：默认关闭，可选择只看下一条。"></a><br>
  <sub>左：本地整理模式。右：用示例配置展示诊断入口，未采集听写内容。</sub>
</p>

## 从源码安装

### 1. 准备 Windows 构建环境

按 [Tauri 的 Windows 指南](https://v2.tauri.app/start/prerequisites/) 准备 Microsoft C++ Build Tools、Windows SDK、WebView2 和 Rust 稳定版 MSVC 工具链。另需 [Node.js 24](https://nodejs.org/)、[pnpm 11](https://pnpm.io/installation) 和兼容 CUDA 12 的 NVIDIA 驱动。目前没有纯 CPU 回退。

在 GitHub 点 **Code → Download ZIP**，解压后，在包含本文件的目录打开 PowerShell。

### 2. 准备运行库并编译

先准备识别引擎。想同时用本地整理和选区改写，请在下面两条 `node` 命令的末尾都加上 `--polish`。`--engines-only` 会把权重留到下一步在应用里下载。

```powershell
node scripts/runtime.mjs --download --engines-only
node scripts/runtime.mjs --check --engines-only
Set-Location app
pnpm install --frozen-lockfile
pnpm exec tauri build --no-bundle
```

打开构建输出 `Built application at` 指向的 `valley.exe`，默认在 `app/src-tauri/target/release/`。如果要移动它，请把仓库根目录里的 `runtime/` 一起放到程序旁。

### 3. 在「设置 → 本地模型」下载权重

| 模型 | 文件大小 | 用途和版本 |
| :--- | ---: | :--- |
| [Cohere Transcribe 2.0](docs/runtime.md#识别模型) | 1.64 GB | 听写必需。2.15B 标准版，采用 `Q8_0` 与编码器前馈层 `Q4_K` 的选择性混合量化。 |
| [Qwen3.5-4B](docs/runtime.md#文字模型) | 2.74 GB | 需要自然整理或选区改写时安装。使用 Unsloth 的 `Q4_K_M` 版本，按需加载。 |

Cohere 目前从 Hugging Face 下载，魔搭暂未核实同版文件。Qwen 可选国内魔搭或 Hugging Face。两份权重都在下载后核对大小和 SHA-256。

![设置页左侧是录音胶囊，右侧是两份模型的文件大小与下载源，使用模拟的待下载状态](docs/media/models.png)

<sub>上图模拟已准备好引擎、还没有权重的状态。程序不会自动下载。</sub>

只装识别引擎时，先在「听写 → 快捷键」里关闭「选中文字后语音改写」。允许 Windows 桌面应用使用麦克风，就能[试第一句](#从记事本试第一句)。

已有权重或需要离线部署？看[手动放置、下载源与 SHA-256 校验](docs/runtime.md)。关闭设置窗口后山谷会留在系统托盘，右键托盘图标可退出。

## 数据与许可

录音默认不落盘。山谷通过系统剪贴板回填文本；开启自动学词后，还会短暂读取原输入框里的更正。配置、词典与可选 API 密钥保存在本机。使用敏感内容前请读[隐私说明](docs/privacy.md)。

山谷代码采用 [GPL-3.0-only](LICENSE)。[liquid-glass](app/src/components/liquid-glass/LICENSE) 和[改编自 Hex 的部分](docs/licenses/)保留 MIT 许可。模型和运行库遵循[各自的上游许可](docs/runtime.md#第三方许可)。

[参与开发与复现演示](CONTRIBUTING.md) · [反馈问题](https://github.com/lingcang728/Valley/issues)

<details>
<summary>English · Valley at a glance</summary>

Valley is a local Chinese dictation app for Windows 10/11 x64 with an NVIDIA GPU (CUDA 12). Press **Left Ctrl + Left Alt** to speak, then press again to insert the text. Cohere Transcribe 2.0 runs locally; optional Qwen3.5-4B cleans up dictation and rewrites selected text. Only the optional API mode sends transcripts and relevant dictionary candidates to a service you choose.

[Build from source](#从源码安装). The repository does not ship binaries, engines or weights. The [UI demo](docs/media/valley.mp4?raw=true) uses a test signal and sample dictionary entries, not live speech recognition.

</details>
