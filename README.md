<div align="center">
  <img src="app/public/valley-icon-1024.png" width="92" height="92" alt="山谷 Valley">
  <h1>山谷 Valley</h1>
  <p><strong>说出来，就写好了。</strong></p>
  <p>Windows 和 Android 上的语音输入。识别在本机跑，想要更通顺的文字，再交给 DeepSeek 整理。</p>

  [![Version](https://img.shields.io/github/v/release/lingcang728/Valley?include_prereleases&color=69b48b&label=version)](https://github.com/lingcang728/Valley/releases)
  [![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-69b48b)](LICENSE)
  [![Windows](https://img.shields.io/badge/Windows-10_/_11-0078D4?logo=windows11&logoColor=white)](#windows)
  [![Android](https://img.shields.io/badge/Android-13+-3DDC84?logo=android&logoColor=white)](#android)

  <p>
    <a href="https://github.com/lingcang728/Valley/releases">下载</a> ·
    <a href="#功能">功能</a> ·
    <a href="#安装">安装</a> ·
    <a href="#隐私">隐私</a> ·
    <a href="#从源码构建">从源码构建</a>
  </p>
</div>

<p align="center">
  <img src="docs/assets/readme/capsule.png" width="100%" alt="胶囊预览：正在录音">
</p>

<table>
  <tr>
    <td width="50%"><img src="docs/assets/readme/models.png" alt="设置页：模式与模型"></td>
    <td width="50%"><img src="docs/assets/readme/hotkeys.png" alt="设置页：快捷键与悬浮球"></td>
  </tr>
</table>

## 功能

- **本地识别**：电脑和手机都跑 Cohere Transcribe 2.0，断网也能用。
- **两种模式**：「忠实听写」原话照写，只去掉嗯、呃这类口头词。「整理」用 DeepSeek 删废话、理顺改口、自动分段。
- **个人词典**：人名、项目名写错了，改一次就会记住。记错了可以撤销。
- **参考屏幕内容**：整理时会看当前窗口里的文字，专名更容易写对。写代码、聊天、写文档各有各的风格。
- **不会贴错窗口**：说完话切走了，结果会放进剪贴板，不会贴到别的窗口里。
- **录音纪要**：录会议或导入音视频，本机转写，再写成带图的纪要，列出决定和待办。手机录的，回家自动交给电脑写。
- **听写回顾**：把今天或最近几天说过的话按事情理成一份。
- **剪贴板历史**：电脑和手机互通，文字、图片都行。
- **手机图片直达电脑**：相册里选好图点分享，电脑自动收下，一次粘贴全部；半天后自动删。截图也能自动进电脑剪贴板。
- **手机连电脑**：扫码配对后，在同一个 Wi-Fi 下同步历史、词典、剪贴板和纪要。手机还能借电脑的显卡来识别。

## 安装

到 [Releases](https://github.com/lingcang728/Valley/releases) 下载。

### Windows

1. 运行 `Valley_*_x64-setup.exe`。安装包没有签名，系统可能会拦一下，点「更多信息 → 仍要运行」。
2. 打开「设置 → 模式与模型」，点「下载」，等识别引擎和 1.64 GB 的模型装好。
3. 光标放进任意输入框，按 `左 Ctrl + 左 Alt` 开始说话，再按一次结束。

推荐用 NVIDIA 显卡，模型约占 1.7 GB 显存。没有的话会改用 Vulkan 或 CPU，速度会慢一些。

想用「整理」，在同一页填上自己的 DeepSeek API Key。

### Android

1. 安装 `Valley_*_android-arm64.apk`，需要 Android 13 以上。
2. 开启无障碍服务，悬浮球要靠它把文字写进其他应用。如果开关是灰的，先到系统的应用详情页，在右上角菜单里点「允许受限制的设置」。
3. 等模型下载完。弹出键盘时会出现悬浮球，点一下开始说话，再点一下结束。

模型运行时约占 3 GB 内存，建议用内存大一点的手机。也可以在设置里换成 690 MB 的 Fun-ASR-Nano，省内存，但专名更容易认错。

## 手机上的速度

在 OPPO Find X9（天玑 9500）上，改过的 [transcribe.cpp](android/patches) 比原来快了不少：

| | 改之前 | 改之后 |
| --- | ---: | ---: |
| 加载模型 | 10.3 秒 | **3.4 秒** |
| 识别 6.5 秒录音 | 1.91 秒 | **1.05 秒** |

编码器走 Arm KleidiAI 的 SME2 指令，解码器走 `CPU_REPACK`，线程固定在大核上。

## 隐私

- 识别默认在自己的设备上做，录音不上传。用手机借电脑显卡时，声音只在局域网里加密传给你配对的电脑。
- 填了千问 API Key 才可能上传录音：「太慢时」（填 Key 后的默认）只在本机认得太慢或识别失败时，把那一段录音发给阿里云的千问识别；「一直用」每段都发；「不用」从不发。
- 「忠实听写」不联网，除非把云端识别设成「一直用」。
- 「整理」会把识别出的文字、可能用到的词和当前窗口的文字（最多 6000 字）发给 DeepSeek。密码框不读，看着像密码、密钥或链接的行会去掉。
- 「录音纪要」和「听写回顾」只把文字发给 DeepSeek，录音留在自己的设备上。回顾要你点了才开始。
- 剪贴板历史、图片、文件和手机通知只在你的电脑和手机之间加密传，应用标为敏感的内容不记。
- 历史和词典存在本机的 `%APPDATA%\local.valley.voice`，只存文字。API Key 也在这里，用当前 Windows 账户加密，拷到别的电脑打不开。

## 从源码构建

需要 [Rust](https://rustup.rs/)、Node.js 22.6 以上、[pnpm](https://pnpm.io/) 和 Visual Studio C++ 生成工具。

```powershell
git clone https://github.com/lingcang728/Valley.git
cd Valley/app
pnpm install
pnpm exec tauri build
```

Android 版用 `scripts/build-android.ps1` 构建，另需 JDK 21、Android SDK 36 和 NDK 28.2。脚本里的缓存目录是 `G:\build_cache`，先改成你自己的。

桌面代码在 [`app/`](app)，安卓代码在 [`android/`](android)，每个设计决定的来由记在 [`docs/decisions.md`](docs/decisions.md)。

## 反馈

有问题或想法，直接[提 Issue](https://github.com/lingcang728/Valley/issues)。

## 致谢

- [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp)：识别引擎
- [Cohere Transcribe 2.0 GGUF](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF)、[Fun-ASR-Nano GGUF](https://huggingface.co/handy-computer/Fun-ASR-Nano-2512-gguf)：识别模型
- [Alight](https://github.com/lingcang728/Alight)：界面组件

## 许可证

[GPL-3.0](LICENSE)。识别模型和第三方组件按各自的许可证使用。山谷键盘的词库由[白霜拼音](https://github.com/gaboolic/rime-frost)（GPL-3.0）、[万象拼音](https://github.com/amzxyz/rime-wanxiang)（CC BY 4.0）和[雾凇拼音](https://github.com/iDvel/rime-ice)（GPL-3.0）合并而成，录音纪要的图文画法来自 [Taplog](https://github.com/lingcang728/Taplog)（MIT），表情表来自 [Unicode](https://unicode.org/Public/emoji/)（[Unicode License](https://www.unicode.org/license.txt)），`flag_tw.png` 来自 [Noto Emoji](https://github.com/googlefonts/noto-emoji)（公有领域），桌面端的国旗字体取自 [Twemoji](https://github.com/twitter/twemoji)（CC BY 4.0，经 [country-flag-emoji-polyfill](https://github.com/talkjs/country-flag-emoji-polyfill) 裁剪）。
