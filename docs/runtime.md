# 识别组件与手动安装

## 建议使用应用内下载

安装到当前用户有写入权限的本地目录，进入「听写 → 模式」或「设置 → 关于 → 识别模型」，点「下载」。使用已有组件时按钮只显示缺少的部分。引擎安装使用 Windows PowerShell、系统 curl 和 tar，模型通过 Hugging Face 下载。脚本按固定 SHA-256 检查下载包，模型还会检查大小。已有运行库目录只检查所需文件，手动提供的模型可能显示为「本地模型」。

需要 Windows 10/11 x64、WebView2、支持 CUDA 12 的 NVIDIA 显卡及兼容驱动。请为模型、引擎、安装过程的临时文件预留数 GB。安装包不含模型和显卡驱动。

## 下载被拦截时

1. 从[本版发布页](https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.2)获取 `Valley-Engines.ps1`，核对 SHA256SUMS.txt。关闭山谷，在脚本所在目录打开 PowerShell，运行下列命令。将路径改成你自己安装山谷的位置。

   ```powershell
   .\Valley-Engines.ps1 -Download -InstallDir 'D:\Apps\Valley'
   .\Valley-Engines.ps1 -Check -InstallDir 'D:\Apps\Valley'
   ```

   引擎目录是 `valley.exe` 旁边的 `runtime\transcribe.cpp\transcribe-native-windows-x86_64-cuda\`。如果系统限制执行脚本，请遵守本机策略。可用 `-List` 查看归档及校验值，使用 `-ArchiveDir` 代替 `-Download` 从已有归档安装。程序不会覆盖不完整的旧引擎目录。
2. 重新打开山谷，在「听写 → 模式」下载模型。也可以手动下载[固定版本 GGUF](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/resolve/6116912e38eeb11eca8382fa44f57417b4bddfa2/cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf)，核对下表，把文件原名放在安装目录下的 `runtime\transcribe.cpp\models\`。应用内下载的模型在 `%LOCALAPPDATA%\local.valley.voice\models\`，验证通过后优先使用。
3. 重启山谷，在「忠实听写」下试一句。看不到文字时，先看操作系统的麦克风权限和「听写 → 麦克风」的电平，再检查显卡驱动和运行库是否完整。

| 项目 | 版本或校验值 |
| --- | --- |
| 原始模型 | [Cohere Transcribe 2.0](https://huggingface.co/CohereLabs/cohere-transcribe-2.0)，标准版 |
| 量化文件 | [Q8_0 / FFN Q4_K](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF)，1,644,573,056 字节 |
| SHA-256 | `9b35f7df94743346619d7af2b80ef3475e0b446ba600a197f3c3ec48564a59b3` |
| 引擎 | [transcribe.cpp v0.6.0](https://github.com/handy-computer/transcribe.cpp/releases/tag/v0.6.0)，Windows x86_64 CUDA |
| 依赖 | NVIDIA CUDA Runtime 12.8.90、cuBLAS 12.8.4.1。固定链接与摘要见[安装脚本](../scripts/Valley-Engines.ps1) |

Cohere 权重与 GGUF 使用 Apache-2.0。transcribe.cpp 和 NVIDIA 组件各自适用上游许可。重新分发运行库时请先核对各自条款。
