<p align="center"><strong>简体中文</strong> · <a href="README.en.md">English</a></p>

<p align="center">
  <img src="app/public/valley-icon-1024.png" width="104" height="104" alt="">
</p>

<h1 align="center">山谷 Valley</h1>

<p align="center">
  <strong>Windows 本地中文语音输入法</strong><br>
  在输入框里按一次 <kbd>左 Ctrl</kbd> + <kbd>左 Alt</kbd>（可自定义）开始说话，再按一次，文字就写到光标处。
</p>

<p align="center">
  <a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.1/Valley_0.1.0-preview.1_x64-setup.exe"><strong>下载 Windows 安装包</strong></a>　·　<a href="#安装与首次使用">安装步骤</a>　·　<a href="https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.1">版本说明</a>　·　<a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.1/Valley-Demo-4K60.mp4">界面演示 · 4K 60 fps</a>
</p>

<p align="center">
  <a href="https://github.com/lingcang728/Valley/releases/download/v0.1.0-preview.1/Valley-Demo-4K60.mp4">
    <img width="960" src="docs/media/valley-cover.webp" alt="查看山谷 4K 60 fps 界面演示：切换听写卡片、检查电平、试用词典和预览录音胶囊。">
  </a>
</p>

只想听写，装一个 **Cohere Transcribe 2.0** 就够了。想让山谷听懂你说到一半的改口，或用一句话改写选中的文字，再加上 **Qwen3.5-4B**。两个模型都在本机运行，离线可用，无需 API Key。

## 从记事本试第一句

[装好山谷](#安装与首次使用)后，到「听写 → 模式」选「忠实听写」。打开记事本，点一下空白文档，按说话键试试：「明天下午三点，我把初稿发给小林。」

<p align="center">
  <img src="docs/media/capsule.gif" alt="录音胶囊：左边取消，右边完成，中间的波形跟随音量变化。">
</p>

在「听写 → 快捷键」可以切换到「按住说话」，松手就结束。录音时按住波形可拖动胶囊，按 <kbd>Esc</kbd> 取消。想再粘贴上一条，按 <kbd>左 Ctrl</kbd> + <kbd>右 Shift</kbd> + <kbd>V</kbd>（可自定义）。

| 用鼠标开始和结束 | 试试小声说话 |
| :--- | :--- |
| ![快速左右晃动鼠标，点击悬浮球开始录音，再点一次完成](docs/media/mouse.gif) | ![轻声测试先测底噪，再显示说话时的电平和两者的差值](docs/media/quiet-voice.gif) |
| 快速左右或上下大幅晃动鼠标三个来回。点屏幕中央的悬浮球开始说话，再点一次完成，右键取消。 | 在「听写 → 麦克风 → 轻声测试」点「开始」。先安静 2 秒，再用平时的音量轻声说 4 秒，看声音比底噪高出多少。 |

换到另一个窗口？在结果条里检查、复制这一句。

## 把 git hub 写成 GitHub

在「词典 → 试一句」输入 `请把 type script 的示例和 mark down 文档发到 git hub。`，就能看到 TypeScript、Markdown 和 GitHub 三处替换。

![词典用绿色标出 TypeScript、Markdown 和 GitHub](docs/media/dictionary.png)

- **自己的名字和项目名**：在「学词」填入标准写法，也可以补上经常听错的写法。
- **改过的词自动记住**：听写后，直接在原输入框里纠正拼写。不同次听写里重复出现、读音或拼写相近的英文专名更正可以自动收入。中文和有歧义的改动由你确认。
- **英文近音纠正**：打开后，山谷会尝试把 `type skript` 改成词典里的 `TypeScript`。这个选项默认关闭。「试一句」用琥珀色标出近音纠正，用绿色标出已知别名。

## 哪些话要整理，由你选

| 模式 | 怎么处理 | 用到什么 |
| :--- | :--- | :--- |
| 忠实听写 | 尽量保留原话，去掉部分口头语和重复，整理标点，套用词典。 | 本机 Cohere |
| 自然整理 | 处理改口和断句。参考当前窗口里的术语。 | 本机 Cohere + Qwen |
| 深度润色 | 把转写和相关词典候选发给你指定的文本 API，音频留在本机。 | 本机 Cohere + 兼容 Chat Completions 的服务 |

**改写一段现成的文字。** 在支持的输入框里选中文字，停留一秒，点「改写」，说「精简成一句话」或「翻译成英文」。改写由本地 Qwen 完成。

**看看哪一步改了你的话。** 在「听写 → 诊断」点「只看下一条」，切到记事本说一句，再回来对照识别原文、规则与词典处理结果、最终结果。支持忠实听写和自然整理。离开卡片或开启满两分钟后，对照自动清除。

<p align="center">
  <a href="docs/media/local.png"><img src="docs/media/local.png" width="48%" alt="自然整理使用本机的 Cohere 和 Qwen。"></a>
  <a href="docs/media/comparison.png"><img src="docs/media/comparison.png" width="48%" alt="诊断卡片里的「只看下一条」。"></a>
</p>

## 安装与首次使用

**系统要求：** Windows 10/11 x64、支持 CUDA 12 的 NVIDIA 显卡和兼容驱动。

1. 从 [v0.1.0-preview.1 发布页](https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.1) 下载 `Valley_0.1.0-preview.1_x64-setup.exe` 和 `Valley-Engines.ps1`。校验值见发布页。
2. 安装山谷，先保持程序退出。在脚本所在目录打开 PowerShell，运行下面的命令安装识别引擎。想同时使用自然整理和选区改写，在命令末尾加 `-Polish`。

   ```powershell
   .\Valley-Engines.ps1 -Download
   ```

   如果更改过安装目录，追加 `-InstallDir 'D:\Valley'`，替换为自己的安装路径。也可以[手动放置引擎](docs/runtime.md#已经有文件应该放在哪里)。
3. 打开山谷，在「设置 → 本地模型」下载需要的模型。允许 Windows 桌面应用访问麦克风，就可以[试第一句](#从记事本试第一句)。

| 模型 | 下载大小 | 用途与版本 |
| :--- | ---: | :--- |
| [Cohere Transcribe 2.0](docs/runtime.md#识别模型) | 1.64 GB | 听写必需。2.15B 标准版，采用 `Q8_0` 和编码器前馈层 `Q4_K` 混合量化。 |
| [Qwen3.5-4B](docs/runtime.md#文字模型) | 2.74 GB | 自然整理和选区改写。Unsloth `Q4_K_M` 版，按需加载。 |

Cohere 从 Hugging Face 下载，Qwen 可选魔搭或 Hugging Face。下载后会校验文件大小和 SHA-256。只安装识别引擎时，请在「听写 → 快捷键」关闭「选中文字后语音改写」。

![在「设置 → 本地模型」查看两个模型的大小和下载源](docs/media/models.png)

关掉设置窗口后山谷会留在系统托盘。右键托盘图标可以退出。已有模型或需要离线部署？见[运行库、模型目录与校验](docs/runtime.md)。

## 从源码安装

按 [Tauri 的 Windows 指南](https://v2.tauri.app/start/prerequisites/) 准备 Microsoft C++ Build Tools、Windows SDK、WebView2 和 Rust 稳定版 MSVC 工具链。另需 [Node.js 24](https://nodejs.org/) 和 [pnpm 11](https://pnpm.io/installation)。

从 GitHub 下载源码，解压后在仓库根目录打开 PowerShell。要同时安装文字引擎，给下面两条 `node` 命令都加上 `--polish`。

```powershell
node scripts/runtime.mjs --download --engines-only
node scripts/runtime.mjs --check --engines-only
Set-Location app
pnpm install --frozen-lockfile
pnpm exec tauri build --no-bundle
```

打开构建输出指向的 `valley.exe`，默认在 `app/src-tauri/target/release/`，然后在「设置 → 本地模型」下载权重。移动程序或自定义构建目录时，请把 `runtime/` 放到程序旁，或设置 `VALLEY_ASSETS`。

## 数据与许可

录音默认不保存为文件。山谷通过 Windows 剪贴板回填文本。开启自动学词后，它还会短暂读取原输入框里的更正。配置和词典保存在本机。可选的 API 密钥以明文保存在本机配置文件中。详见[隐私说明](docs/privacy.md)。

山谷代码采用 [GPL-3.0-only](LICENSE)。[liquid-glass](app/src/components/liquid-glass/LICENSE) 和[改编自 Hex 的部分](docs/licenses/)保留 MIT 许可。模型和运行库遵循[各自的上游许可](docs/runtime.md#第三方许可)。

[参与开发与复现演示](CONTRIBUTING.md) · [反馈问题](https://github.com/lingcang728/Valley/issues)
