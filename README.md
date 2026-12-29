<div align="center">
  <img src="app/public/valley-icon-1024.png" width="92" height="92" alt="山谷 Valley">
  <h1>山谷 Valley</h1>
  <p><strong>说出来，就写好了。</strong></p>
  <p>Windows 与 Android 语音输入工具：语音在自己的设备上识别，需要时再交给 DeepSeek 整理成通顺的文字。</p>

  [![Windows](https://img.shields.io/badge/Windows-0.1.0--preview.2-0078D4?logo=windows11&logoColor=white)](#windows)
  [![Android](https://img.shields.io/badge/Android_13+-0.4.6-3DDC84?logo=android&logoColor=white)](#android)
  [![Tauri 2](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](app)
  [![Rust](https://img.shields.io/badge/Rust-core-B7410E?logo=rust&logoColor=white)](app/src-tauri)

  <p>
    <a href="#核心功能">核心功能</a> ·
    <a href="#实测数据">实测数据</a> ·
    <a href="#开始使用">开始使用</a> ·
    <a href="#隐私与联网">隐私与联网</a> ·
    <a href="docs/decisions.md">设计决定</a>
  </p>
</div>

> [!NOTE]
> 山谷还在预览阶段。Windows 可以下载 [12 月 19 日的预览安装包](https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.2)，它比当前源码旧；想用最新功能或 Android 版，需要从源码构建。它是个人独立项目，与 Cohere、DeepSeek 均无隶属关系。

<p align="center">
  <img src="docs/assets/readme/capsule.png" width="100%" alt="胶囊预览：录音、整理和结果提示的六种状态"><br>
  <sub><b>录音胶囊</b> · 说话、整理、完成，都在一个小胶囊里</sub>
</p>

<table>
  <tr>
    <td width="50%" align="center">
      <img src="docs/assets/readme/models.png" alt="设置页：本地识别模型、云端整理模型与应用风格"><br>
      <sub><b>模式与模型</b> · 本地识别与云端整理分开设置</sub>
    </td>
    <td width="50%" align="center">
      <img src="docs/assets/readme/hotkeys.png" alt="设置页：说话快捷键、粘贴上一条与悬浮球"><br>
      <sub><b>快捷键与悬浮球</b> · 按键触发，也可以晃动鼠标呼出</sub>
    </td>
  </tr>
</table>

## 核心功能

- **语音在本机识别。** 桌面和手机都运行 Cohere Transcribe 2.0 量化模型。桌面依次尝试 CUDA、Vulkan 和 CPU，手机用 CPU 离线识别。
- **两种模式。** 「忠实听写」全程离线，只去掉口头词并套用词典。「整理」会调用 DeepSeek 处理改口、断句和分段，没有网络或没填 Key 时直接给出识别原文。
- **认得你常说的词。** 个人词典可以存别名、语境提示和快捷短语。手动改过的错词会自动学习，学错了可以一键撤销。
- **看得懂上下文。** 整理模式会参考光标附近和窗口里的可见文字来判断专名，并按前台应用切换风格：写代码、聊天或正式文档。
- **不写错地方。** 松开说话键时锁定目标窗口。整理期间切走窗口，结果会改为复制并提示，不会粘贴到别处。
- **手机和电脑互通。** 扫码配对后在同一局域网直连，同步历史和词典。手机还可以借用电脑显卡识别，连不上时自动换回本机。

## 实测数据

以下结果来自作者自己的手机，设备为 OPPO Find X9（天玑 9500）。通过[三个 transcribe.cpp 补丁](android/patches)，把编码器权重交给 Arm KleidiAI SME2，解码器权重交给 `CPU_REPACK`，并复用绑定大核的线程池。

| 项目 | 优化前 | 优化后 |
| --- | ---: | ---: |
| 冷启动加载模型 | 10.3 秒 | **3.4 秒** |
| 识别同一段 6.5 秒录音 | 1.91 秒 | **1.05 秒** |

手机默认使用 Cohere Transcribe 2.0（1.64 GB），也可以换成更小的 Fun-ASR-Nano 2512（690 MB）。它占用的内存少得多，但更容易认错项目名和英文术语。

## 开始使用

### Windows

预览安装包支持 64 位 Windows 10 / 11，需要支持 CUDA 12 的 NVIDIA 显卡。安装包没有签名，Windows 可能会弹出提醒。

从源码构建需要 64 位 Windows、[Rust](https://rustup.rs/)、Node.js 22.6 以上、[pnpm](https://pnpm.io/) 和 Visual Studio C++ 生成工具。有 NVIDIA 显卡时识别最快，默认模型约占 1.7 GB 显存。

```powershell
git clone https://github.com/lingcang728/Valley.git
cd Valley

# 下载识别引擎，文件会核对 SHA-256
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/Valley-Engines.ps1 -Download

cd app
pnpm install
pnpm exec tauri build --no-bundle
```

第一次使用：

1. 打开「设置 → 模式与模型」，下载约 1.64 GB 的识别模型。
2. 想用整理模式，就填入自己的 DeepSeek API Key。只用忠实听写可以跳过。
3. 把光标放进任意输入框，按 `左 Ctrl + 左 Alt` 开始说话，再按一次结束。快捷键可以在设置里改。

### Android

需要 Android 13 以上的 64 位 ARM 手机，构建时需要 JDK 21、Android SDK 36 和 NDK 28.2。

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/build-android.ps1 -Install
```

脚本里的缓存目录写的是作者电脑的 `G:\build_cache`，在别的电脑上构建前要先改成自己的路径。安装后需要开启无障碍服务，悬浮球才能把文字写进其他应用。

## 隐私与联网

- **录音不上云。** 语音只在自己的设备上识别。开启手机借用电脑显卡时，声音会经局域网加密传到已配对的电脑。
- **忠实听写不联网。** 模型下载完成后可以一直离线使用。
- **整理模式会发送文字。** 发给 DeepSeek 的内容包括识别文字、候选词，以及最多 6000 字的窗口可见文字。密码框不读取，像密码、密钥和链接的行会被过滤。
- **历史只存文字。** 桌面端的配置、词典和历史放在 `%APPDATA%\local.valley.voice`，API Key 以明文保存在其中的 `config.json`。
- **局域网直连。** 手机与电脑用 TLS 1.3 通信并核对证书指纹，没有中转服务器。

## 项目结构

| 目录 | 内容 |
| --- | --- |
| [`app/`](app) | Tauri 2 + React 桌面应用，`src-tauri/` 是 Rust 核心 |
| [`app/src-tauri/valley-text/`](app/src-tauri/valley-text) | 断句、词典替换、整理提示词和防护规则，双端共用 |
| [`app/src-tauri/valley-store/`](app/src-tauri/valley-store) | 历史、词典和局域网同步，双端共用 |
| [`android/`](android) | Android 原生应用、Rust JNI 核心和 transcribe.cpp 补丁 |
| [`eval/`](eval) | 模型对比、录音回放和回归脚本，不含录音与听写原文 |
| [`docs/decisions.md`](docs/decisions.md) | 每项设计决定的原因、日期和实验记录 |

提交前运行：

```powershell
cd app
pnpm check
pnpm build
cd src-tauri
cargo test --release --lib -p valley -p valley-text -p valley-store
```

## 反馈与致谢

遇到问题或有建议，欢迎[提交 Issue](https://github.com/lingcang728/Valley/issues)。

语音识别基于 [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp)，默认模型使用 [Cohere Transcribe 2.0 GGUF](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF)，可选模型使用 [Fun-ASR-Nano GGUF](https://huggingface.co/handy-computer/Fun-ASR-Nano-2512-gguf)。界面组件来自 [Alight](https://github.com/lingcang728/Alight)。模型与第三方组件遵循各自的许可证，相关商标归各自权利人所有。
