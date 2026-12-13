## Windows x64 预览版

- **Valley_0.1.0-preview.1_x64-setup.exe**：山谷安装程序。
- **Valley-Engines.ps1**：按固定版本下载并核验本地推理运行库，不需要 Node.js。
- **Valley-Demo-4K60.mp4**：4K、60 帧的界面演示。
- **SHA256SUMS.txt**：文件校验值。
- **THIRD-PARTY-NOTICES.md**：随安装包分发的第三方许可声明。

### 第一次使用

1. 在 Windows 10/11 x64、配有支持 CUDA 12 的 NVIDIA 显卡和驱动的电脑上，安装山谷。
2. 从本页下载运行库脚本。在该文件所在目录打开 PowerShell，运行 `./Valley-Engines.ps1 -Download`。如果也要用本地整理和选区改写，加上 `-Polish`。若没有装在默认目录，用 `-InstallDir` 指向 `valley.exe` 所在文件夹。也可以按[运行库文档](https://github.com/lingcang728/Valley/blob/main/docs/runtime.md)手动准备。
3. 打开山谷，在 **设置 → 本地模型** 下载 Cohere Transcribe 2.0。需要本地整理时，再下载 Qwen3.5-4B。

安装包为未签名的预览版。可以用 PowerShell 的 `Get-FileHash -Algorithm SHA256` 核对下载文件。
