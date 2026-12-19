<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong></p>
<p align="center"><img src="app/public/valley-icon-1024.png" width="86" alt=""></p>
<h1 align="center">Valley · 山谷</h1>
<p align="center"><strong>Dictate Chinese into the active text field on Windows.</strong></p>
<p align="center"><a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.2/Valley_0.1.0-preview.2_x64-setup.exe"><strong>Download for Windows x64</strong></a> · <a href="https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.2">Release notes and checksums</a></p>
<p align="center"><img src="docs/media/capsule.gif" alt="The dictation bar shows a waveform between cancel and finish."></p>

Press **Left Ctrl + Left Alt**, speak, then press the same keys again. Valley puts the result at your cursor. It can also handle mid-sentence corrections and turn a spoken list into paragraphs. The interface is in Simplified Chinese.

## First run

You need **64-bit Windows 10 or 11, an NVIDIA GPU with CUDA 12 support and a compatible driver**. Initial setup requires internet access. The 1.64 GB mixed-precision Cohere Transcribe 2.0 model and the recognition libraries are separate downloads.

1. Install Valley. Under **听写 → 模式** (Dictation → Mode) or **设置 → 关于 → 识别模型** (Settings → About), click **下载** (Download) to install the engine and model. A green checkmark appears when ready. See [manual setup](docs/runtime.md) if downloads are blocked.
2. Choose **忠实听写** (Local dictation). Allow microphone access for desktop apps, click inside Notepad and try the shortcut. No account or API key is needed.
3. For optional cleanup, choose **整理** and enter a [DeepSeek API key](https://platform.deepseek.com/api_keys). The default endpoint is `https://api.deepseek.com` and the model is `deepseek-flash`. Click **测试连通** to test it. [API charges](https://api-docs.deepseek.com/quick_start/pricing/) may apply.

| Mode | What it does | What leaves Valley |
| --- | --- | --- |
| 忠实听写 | Local speech recognition, light cleanup and dictionary substitutions | Nothing during dictation |
| 整理 (default) | Handles false starts, corrections and paragraphs | Transcript, relevant terms and up to 6,000 characters of foreground window text sent to DeepSeek API |

Valley never sends your microphone audio to DeepSeek. Missing credentials or a failed cleanup request falls back to the local transcript. For sensitive work, choose 忠实听写 and stop any other recording software.

## Everyday use

- Correct a name in the original field. Valley can learn longer corrections and queues ambiguous ones in **词典 → 待确认** for review. Try `git hub` in **试一句**.
- Shake the mouse back and forth three times to bring up a floating button. Click to start or finish, right-click to cancel. Drag the waveform to reposition it.
- If focus moves, look for the result card. **Left Ctrl + Right Shift + V** pastes the last result again. Change shortcuts or use hold-to-talk under **听写 → 快捷键**.
- **洞察** shows word counts, time, activity and estimated API costs. Check your provider's bill for actual charges.

## Optional Typeless integration

Open **听写 → 模式 → 历史记录** and click **同步 Typeless** to import completed local history for search and copying. Playback uses the original local files when present. This does not transfer your subscription, account or personal dictionary.

To record with both apps, choose **隐藏跟录** (hide the other bar and suppress duplicate paste) or **同时显示** (keep both bars visible) under **设置 → 关于 → Typeless 协同**. Keep both running with the same hotkey and trigger. Compare paired drafts in **双录对照** and copy the one you prefer. See the [side-by-side Notepad demo](docs/compare.md).

Paired recording is off by default. Typeless handles audio independently and may use the network. Compatibility, duplicate suppression and streaks are not guaranteed. Other simulated paste shortcuts may be affected.

## Local data

Settings, dictionary and history live under `%APPDATA%\local.valley.voice\`. Your API key is stored as plain text in `config.json`. Keep this file private. History and login startup are on by default. Disable them in **历史记录 → 记录设置** and **设置 → 关于**. Valley history does not store audio. Optional diagnostics can retain the latest recording.

[Privacy](docs/privacy.md) · [Build from source](CONTRIBUTING.md) · [GPL-3.0-only](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.md)
