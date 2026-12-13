<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong></p>

<p align="center">
  <img src="app/public/valley-icon-1024.png" width="104" height="104" alt="">
</p>

<h1 align="center">Valley 山谷</h1>

<p align="center">
  <strong>On-device Chinese dictation for Windows</strong><br>
  Press <kbd>Left Ctrl</kbd> + <kbd>Left Alt</kbd> (customizable) to speak. Press again to insert the text at your cursor.
</p>

<p align="center">
  <a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.1/Valley_0.1.0-preview.1_x64-setup.exe"><strong>Download for Windows</strong></a> · <a href="#installation">Installation</a> · <a href="https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.1">Release notes</a> · <a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.1/Valley-Demo-4K60.mp4">4K 60 fps UI demo</a>
</p>

<p align="center">
  <a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.1/Valley-Demo-4K60.mp4">
    <img width="960" src="docs/media/valley-cover.webp" alt="Watch Valley in 4K at 60 fps: dictation controls, microphone levels, dictionary replacements and the recording capsule.">
  </a>
</p>

**Cohere Transcribe 2.0** is the only model you need for dictation. Add **Qwen3.5-4B** if you want Valley to handle mid-sentence corrections or rewrite selected text by voice. Both models run offline on your computer, with no API key.

## Try your first sentence in Notepad

After [installing Valley](#installation), go to **听写 → 模式** (Dictation → Mode) and choose **忠实听写**. Click in a blank Notepad document, press your dictation shortcut and say something like “明天下午三点，我把初稿发给小林。” Press the shortcut again to finish.

<p align="center">
  <img src="docs/media/capsule.gif" alt="The recording capsule has Cancel on the left, Finish on the right and a live waveform in between.">
</p>

Prefer push-to-talk? Choose **按住说话** under **听写 → 快捷键** (Dictation → Shortcuts). Hold the keys while you speak and release to finish. Drag the waveform to move the recording capsule or press <kbd>Esc</kbd> to cancel recording. To paste the last result again, press <kbd>Left Ctrl</kbd> + <kbd>Right Shift</kbd> + <kbd>V</kbd> (customizable).

| Dictate with the mouse | Check your quiet voice |
| :--- | :--- |
| ![Shake the mouse, then click the floating microphone to start and finish](docs/media/mouse.gif) | ![The quiet-voice test measures room noise, speech level and the difference in decibels](docs/media/quiet-voice.gif) |
| Move the mouse quickly back and forth three times, horizontally or vertically. Click the floating microphone in the middle of the screen to start. Click again to finish, or right-click to cancel. | Under **听写 → 麦克风 → 轻声测试**, click **开始**. Stay quiet for two seconds, then speak softly for four. Valley shows how far your voice rises above the background noise. |

Switching windows? Review and copy the transcript from the result bar.

## Turn “git hub” into “GitHub”

Open **词典 → 试一句** (Dictionary → Try a sentence) and enter `请把 type script 的示例和 mark down 文档发到 git hub。` to see three replacements: TypeScript, Markdown and GitHub.

![The dictionary highlights TypeScript, Markdown and GitHub in green](docs/media/dictionary.png)

- **Names and project terms:** Add the preferred spelling under **学词** and include common misrecognitions as aliases.
- **Learn from corrections:** Edit a word in the original text field after dictating. Valley can learn repeated corrections to similar-sounding or similarly spelled English names across separate dictations. You review Chinese terms and ambiguous changes.
- **English sound-alikes:** Turn on **英文近音纠正** to match phrases like `type skript` to `TypeScript`. This option is off by default. The preview marks sound-alikes in amber and known aliases in green.

## Choose how much to change

| Mode | What it does | What you need |
| :--- | :--- | :--- |
| 忠实听写 · Dictation | Keeps your wording, removes some fillers and repetitions, adjusts punctuation and applies your dictionary. | Local Cohere |
| 自然整理 · Local cleanup | Handles corrections and sentence breaks. Can use terms from the current window. | Local Cohere + Qwen |
| 深度润色 · API editing | Sends the transcript and relevant dictionary candidates to your text API. Audio stays on your computer. | Local Cohere + a Chat Completions-compatible service |

**Rewrite existing text.** Select text in a supported editor, wait a second and click **改写**. Say “精简成一句话” (shorten this to one sentence) or “翻译成英文” (translate this into English). Qwen handles the rewrite locally.

**See what changed.** Choose **听写 → 诊断 → 只看下一条** and dictate a sentence in Notepad. Return to compare the raw transcript, the result after rules and dictionary replacements, and the final text. This works in the first two modes. The comparison clears when you leave the card or two minutes after you enable it.

<p align="center">
  <a href="docs/media/local.png"><img src="docs/media/local.png" width="48%" alt="Local cleanup with Cohere and Qwen."></a>
  <a href="docs/media/comparison.png"><img src="docs/media/comparison.png" width="48%" alt="The one-shot comparison control on the Diagnostics card."></a>
</p>

## Installation

**Requirements:** Windows 10 or 11 x64, an NVIDIA GPU with CUDA 12 support and a compatible driver.

1. Get `Valley_0.1.0-preview.1_x64-setup.exe` and `Valley-Engines.ps1` from the [v0.1.0-preview.1 release](https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.1). See the release page for checksums.
2. Install Valley and leave it closed. Open PowerShell in the folder containing the script and install the recognition engine. Add `-Polish` to include the text engine for local cleanup and rewriting.

   ```powershell
   .\Valley-Engines.ps1 -Download
   ```

   If you installed Valley elsewhere, append `-InstallDir 'D:\Valley'`, replacing the example with your installation path. You can also [set up the runtime manually](docs/runtime.md#已经有文件应该放在哪里).
3. Open Valley and download the models you need in **设置 → 本地模型** (Settings → Local models). Allow desktop apps to use your microphone in Windows, then [try your first sentence](#try-your-first-sentence-in-notepad).

| Model | Download size | Purpose and version |
| :--- | ---: | :--- |
| [Cohere Transcribe 2.0](docs/runtime.md#识别模型) | 1.64 GB | Required for dictation. Standard 2.15B model with mixed quantization: `Q8_0` and `Q4_K` for encoder feed-forward layers. |
| [Qwen3.5-4B](docs/runtime.md#文字模型) | 2.74 GB | Optional for local cleanup and selection rewrites. Unsloth’s `Q4_K_M` version, loaded on demand. |

Cohere downloads from Hugging Face. For Qwen, choose ModelScope or Hugging Face. Valley verifies each file’s size and SHA-256 digest. If you installed only the recognition engine, turn off **选中文字后语音改写** (rewrite selected text by voice) under **听写 → 快捷键**.

![The local models card shows download sources and file sizes for both models](docs/media/models.png)

Closing the settings window leaves Valley in the system tray. Right-click the tray icon to quit. For an offline setup or existing model files, see [runtimes, paths and checksums](docs/runtime.md) (Chinese).

## Build from source

Follow the [Tauri prerequisites for Windows](https://v2.tauri.app/start/prerequisites/) for Microsoft C++ Build Tools, Windows SDK, WebView2 and the stable Rust MSVC toolchain. Install [Node.js 24](https://nodejs.org/) and [pnpm 11](https://pnpm.io/installation).

Open PowerShell at the repository root. To include the text engine, add `--polish` to both `node` commands.

```powershell
node scripts/runtime.mjs --download --engines-only
node scripts/runtime.mjs --check --engines-only
Set-Location app
pnpm install --frozen-lockfile
pnpm exec tauri build --no-bundle
```

Open the `valley.exe` shown in the build output, normally in `app/src-tauri/target/release/`. Download the weights under **设置 → 本地模型**. If you move the executable, place the repository’s `runtime/` folder beside it.

## Privacy and licensing

Valley does not save recordings to disk by default. It uses the Windows clipboard to insert text. With automatic learning enabled, it briefly reads corrections in the original field. Settings and dictionary entries stay on your computer. Optional API keys are stored in plain text in the local configuration file. See [privacy details](docs/privacy.md) (Chinese).

Valley is licensed under [GPL-3.0-only](LICENSE). [liquid-glass](app/src/components/liquid-glass/LICENSE) and [code adapted from Hex](docs/licenses/) retain their MIT notices. Models and runtime components have [separate upstream terms](docs/runtime.md#第三方许可).

[Contribute and reproduce the demo](CONTRIBUTING.md) · [Report an issue](https://github.com/lingcang728/Valley/issues)
