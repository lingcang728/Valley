# 山谷 Valley

山谷是一款面向 Windows 的中文语音输入工具。把光标放进输入框，按一次快捷键开始说话，再按一次就能把文字写回去。默认使用本机显卡识别，不需要 API 密钥。

[从源码安装](#从源码安装) · [运行库与模型](docs/runtime.md) · [隐私说明](docs/privacy.md) · [参与开发](CONTRIBUTING.md)

## 可以做什么

| 功能 | 用法 |
| --- | --- |
| 忠实听写 | 保留原意，清理口头语和重复，统一中文标点与词典中的写法。 |
| 自然整理 | 用本地模型整理改口和断句。可以从当前窗口的可见文字中提取术语。 |
| 语音改写 | 在可编辑的输入框中选中文字，停留一秒后点「改写」，再说「精简成一句话」或「翻译成英文」。 |
| 个人词典 | 在同一个输入框里改正听错的词。首次更正进入建议区，符合条件的更正在另一次听写中再次出现后自动加入。 |
| 悬浮球 | 快速左右或上下晃动鼠标三个来回，点击屏幕中央的球开始和结束。按住可以移动，右键取消。 |
| 深度润色 | 可选。使用你配置的兼容 Chat Completions 的服务，转写和相关词典候选会发送到该服务。 |

## 从源码安装

当前提供源码。仓库不包含编译好的程序、推理运行库或模型。初次准备需要联网，完成后忠实听写可以离线使用。

### 1. 准备环境

- Windows 10/11 x64、支持 CUDA 12 的 NVIDIA 显卡和兼容驱动。当前识别引擎固定使用 CUDA。
- 按 [Tauri 的 Windows 环境说明](https://v2.tauri.app/start/prerequisites/) 安装 Microsoft C++ Build Tools、Windows SDK、WebView2 和 Rust 稳定版 MSVC 工具链。
- [Node.js 24](https://nodejs.org/) 和 [pnpm 11](https://pnpm.io/installation)。下载脚本会调用 Windows 自带的 `curl.exe` 和 `tar.exe`。

点击 GitHub 的 **Code → Download ZIP**，解压后在包含本文件的目录打开 PowerShell。

### 2. 下载听写所需文件

只用忠实听写时运行以下命令，下载量约 2.5 GB。

```powershell
node scripts/runtime.mjs --download
node scripts/runtime.mjs --check
```

自然整理和选区改写还需要本地文字模型。需要这些功能时运行以下命令，额外下载约 3.5 GB。

```powershell
node scripts/runtime.mjs --download --polish
node scripts/runtime.mjs --check --polish
```

脚本会校验新下载文件的 SHA-256，并将它们放在 `runtime/`。也可以[查看下载来源并手动放置](docs/runtime.md)。

### 3. 编译并运行

```powershell
Set-Location app
pnpm install --frozen-lockfile
pnpm exec tauri build --no-bundle
```

构建结束时，终端的 `Built application at` 会显示 `valley.exe` 的实际路径。默认在 `app/src-tauri/target/release/`。双击运行，或把程序复制到仓库根目录，与 `runtime/` 并排放置。要移动程序，请同时带上 `runtime/`。

## 第一次听写

1. 允许桌面应用使用麦克风。打开山谷，在「听写」里确认输入设备和电平，先选择「忠实听写」。
2. 打开记事本，点进空白文档。按一次 **左 Ctrl + 左 Alt** 开始说话，再按一次结束。也可以切换成按住说话、松开结束。
3. 录音中按 **Esc** 取消，按住中间的波纹可拖动胶囊。切走窗口后，若无法安全回填，可在结果条中复制文字。
4. **左 Ctrl + 右 Shift + V** 可以再次粘贴上一条结果。关闭设置窗口后程序留在托盘，右键托盘图标可退出。

改写只在能验证选区和可编辑状态的控件中启用。遇到不支持的网页编辑器，可以先在记事本中尝试。没有安装本地文字模型时，请在「听写」里关闭「选中文字后语音改写」。

## 数据和许可

配置与个人词典保存在 `%APPDATA%\local.valley.voice`。录音默认不落盘。山谷使用系统剪贴板回填文字，建议先阅读[隐私说明](docs/privacy.md)。

山谷代码采用 [GNU GPL v3.0](LICENSE)（`GPL-3.0-only`）。内置的 [liquid-glass](app/src/components/liquid-glass/LICENSE) 保留 MIT 许可。其他依赖、模型和运行库的来源见[第三方说明](docs/runtime.md)。
