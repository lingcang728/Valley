# 运行库与模型

山谷需要两类文件：**引擎**是运行推理的 EXE 和 DLL，**权重**是模型的 GGUF 文件。应用内的下载按钮只负责权重，不安装引擎、驱动或系统服务。

## 使用 Windows 安装包

在 [v0.1.0-preview.1 发布页](https://github.com/lingcang728/Valley/releases/tag/v0.1.0-preview.1)下载 `Valley_0.1.0-preview.1_x64-setup.exe` 和 `Valley-Engines.ps1`。前者安装山谷主程序，后者从上游下载并校验引擎。权重由你在应用里选择。需要 Windows 10/11 x64、支持 CUDA 12 的 NVIDIA 显卡和兼容驱动。

预览版安装包和脚本均未签名。请在下载目录打开 PowerShell，核对两份文件的 SHA-256 与发布页公布的值一致后再使用：

```powershell
Get-FileHash -Algorithm SHA256 .\Valley_0.1.0-preview.1_x64-setup.exe, .\Valley-Engines.ps1
```

安装主程序，先不要启动。如果山谷已在运行，请从托盘退出。在脚本所在目录打开 64 位 PowerShell 5.1 或更新版本，运行：

```powershell
.\Valley-Engines.ps1 -Download
.\Valley-Engines.ps1 -Check
```

- **只听写**：上面的命令安装识别引擎和依赖，压缩包合计约 829 MB。
- **自然整理或选区改写**：两条命令都加 `-Polish`，额外下载约 769 MB。以后再加也可以，脚本会跳过文件齐全的已有引擎。以上大小不含模型权重和解压空间。
- **自定义路径**：默认安装在 `%LOCALAPPDATA%\Valley\runtime\`。更改了程序位置时，给命令加上 `-InstallDir 'D:\Valley'`，改为包含 `valley.exe` 的本机绝对路径。
- **离线安装**：`-List -Polish` 显示所需压缩包的来源和校验值。保留上游文件名，下载到本机文件夹后，把 `-Download` 换成 `-ArchiveDir 'E:\Archives'`。脚本使用 Windows 自带的 `tar.exe` 解压，联网时还需 `curl.exe`。
- **检查与手动安装**：`-Check` 仅检查必需文件是否存在，不核验已有 DLL 的内容。脚本不覆盖残缺的引擎目录。系统策略阻止运行脚本时，保留现有安全设置，按[目录结构与来源](#已经有文件应该放在哪里)手动放置。

引擎准备好后打开山谷，按[首次使用说明](../README.md#安装与首次使用)选择模型。

## 从源码准备运行库

构建步骤见[从源码安装](../README.md#从源码安装)。

在 Windows x64 上使用 Node.js 24 和系统自带的 `curl.exe`、`tar.exe`。下面的 PowerShell 命令都在仓库根目录运行。

**先装引擎，再在应用里选模型。** 只用忠实听写和深度润色时，用下面两条命令即可。需要自然整理或选区改写，在每条命令末尾都加 `--polish`。

```powershell
node scripts/runtime.mjs --download --engines-only
node scripts/runtime.mjs --check --engines-only
```

打开山谷，在「设置 → 本地模型」选择下载源。缺少识别引擎或权重时，首次打开会引导到设置页。点击问号可查看所需文件、下载地址、路径和 SHA-256。下载可取消，完成后核对大小和 SHA-256，校验通过才安装。模型下次加载时生效。若旧模型正在运行，从托盘退出并重启山谷。

**直接准备一份可移动的 `runtime/`。** 去掉 `--engines-only`，脚本会把引擎和权重都下载到源码根目录的 `runtime/`。下面是完整配置，若只需要听写，去掉 `--polish`。脚本使用上游地址，权重来自 Hugging Face。

```powershell
node scripts/runtime.mjs --download --polish
node scripts/runtime.mjs --check --polish
```

`--check` 只检查源码目录内的文件，不检查通过 GUI 下载到用户目录的权重。`--list --polish` 可离线列出全部上游文件的 SHA-256 和地址。脚本校验新下载的压缩包再解压，复用已有 EXE 和 DLL，**不会逐一校验旧二进制文件**。从干净目录开始，避免混用运行库。

## 用的是哪两个模型

### 识别模型

[Cohere Transcribe 2.0](https://huggingface.co/CohereLabs/cohere-transcribe-2.0) 是 2.15B 的标准版，山谷用 `transcribe.cpp` 指定中文识别。选用 [devopsfortunato 的选择性混合量化](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/blob/6116912e38eeb11eca8382fa44f57417b4bddfa2/README.md)：只把编码器前馈网络（FFN）的投影权重压到 `Q4_K`，注意力和解码器的主要权重使用 `Q8_0`，对齐头等保留 `F32`。这是对同一个模型分层压缩，不是 Nano 版或中文微调版。

- 文件：[`cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf`](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/tree/6116912e38eeb11eca8382fa44f57417b4bddfa2)，1.64 GB（1.53 GiB）。
- 下载源：Hugging Face。魔搭尚未核实相同版本的文件，不会用其他量化版代替。

### 文字模型

[Qwen3.5-4B](https://huggingface.co/Qwen/Qwen3.5-4B) 负责自然整理和选区改写，按需通过本机 `llama-server.exe` 运行。忠实听写不依赖它，深度润色使用另行配置的文本 API。

- 文件：[`Qwen3.5-4B-Q4_K_M.gguf`](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/tree/e87f176479d0855a907a41277aca2f8ee7a09523)，Unsloth 量化，2.74 GB（2.55 GiB）。
- 应用内可选[魔搭 ModelScope](https://modelscope.cn/models/unsloth/Qwen3.5-4B-GGUF)或 Hugging Face。两条下载路径使用相同的文件大小和 SHA-256 校验，失败不会自动换源。

以上数字只是模型文件大小，不是显存需求。另需为运行库、解压和构建留出空间。两份权重的准确字节数、固定版本地址和校验值见[模型清单](../scripts/models.json)。

## 已经有文件，应该放在哪里？

应用内下载的 GGUF 放在 `%LOCALAPPDATA%\local.valley.voice\models\`。两个模型分别查找，优先使用这个目录中通过校验的推荐版本，否则查找 `runtime/` 下的对应文件。**下载不会改写 `runtime/` 里的同名文件。** 如果用户目录存在未通过校验的同名文件，先核对路径，备份并移走冲突文件，再点「重新检查」。

运行库根目录依次取 `VALLEY_ASSETS` 指定的目录、`valley.exe` 旁的 `runtime/`、标准源码构建目录（`app/src-tauri/target/debug/` 或 `app/src-tauri/target/release/`）对应的仓库根目录下的 `runtime/`。自定义 `CARGO_TARGET_DIR` 时，请指定 `VALLEY_ASSETS` 或将 `runtime/` 放到程序旁。程序选定一个根目录后不会跨目录拼接 DLL。只有运行库跟着程序移动，用户目录下的下载不会一起移动。

```text
runtime/
├── transcribe.cpp/
│   ├── models/
│   │   └── cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf
│   └── transcribe-native-windows-x86_64-cuda/
│       ├── transcribe.dll
│       ├── ggml.dll、ggml-cuda.dll 等引擎依赖
│       └── cudart64_12.dll、cublas64_12.dll、cublasLt64_12.dll
├── llama.cpp/
│   └── bin/
│       ├── llama-server.exe
│       └── 对应版本的 DLL
└── polish/
    └── Qwen3.5-4B-Q4_K_M.gguf
```

如果使用应用内下载，图中的对应 GGUF 可以省略。只使用忠实听写、不启用改写时，可以省略整个 `llama.cpp/` 和 `polish/`。手动准备引擎时，解压后保留对应许可，不要混用两个引擎的同名 DLL。

| 组件 | 来源与文件 |
| --- | --- |
| 识别引擎 | [transcribe.cpp v0.6.0](https://github.com/handy-computer/transcribe.cpp/releases/tag/v0.6.0) 的 `transcribe-native-0.6.0-windows-x86_64-cuda.tar.gz`。将含 `transcribe.dll` 的目录中的 DLL 放入上图的识别引擎目录。 |
| CUDA 依赖 | [NVIDIA CUDA Runtime 12.8.90](https://pypi.org/project/nvidia-cuda-runtime-cu12/12.8.90/#files) 和 [cuBLAS 12.8.4.1](https://pypi.org/project/nvidia-cublas-cu12/12.8.4.1/#files) 的 `win_amd64.whl`。按 ZIP 解压，把两个包中 `bin/` 下的 DLL 放到 `transcribe.dll` 旁。无需安装 Python。 |
| 文字引擎 | [llama.cpp b13171](https://github.com/ggml-org/llama.cpp/releases/tag/b13171) 的 `llama-b13171-bin-win-cuda-12.4-x64.zip` 和 `cudart-llama-bin-win-cuda-12.4-x64.zip`。将两个包的 EXE 和 DLL 放在同一个 `llama.cpp/bin/` 目录。 |

## 排查

- **下载中断**：重新选择下载源或手动放置文件。用 `Get-FileHash -Algorithm SHA256 -LiteralPath '文件路径'` 和清单比对。改名不会转换模型格式。
- **模型已安装，仍然不能听写**：「已安装」指权重通过校验。展开缺少引擎的提示，核对目录层级、所有 DLL、Microsoft Visual C++ 运行库、NVIDIA 驱动和显卡。此版本不自动切换 CPU。
- **自然整理未启动**：核对文字引擎、Qwen 权重和剩余显存。可以先切回忠实听写。
- **录音提示中断**：如果设备掉线，或约 5 秒没有收到驱动送来的音频数据，山谷只在本机尝试保留已经识别的部分，不会自动回填或润色。正常安静几秒和驱动中断是两回事。
- **能识别，不能自动写入**：在记事本空白文档重试，保持原窗口和输入框不变。剪贴板格式不支持或无法验证输入框时，改用结果条的「复制」。不要为排查而公开原音或整个配置目录。

## 第三方许可

- [liquid-glass](https://github.com/bilalgursen/liquid-glass) 保留[上游 MIT 许可](../app/src/components/liquid-glass/LICENSE)。
- 部分代码改编自 [Hex](https://github.com/anomalyco/hex/tree/48df8ee66f84a9aff86f8dfecb386b3daf4fd06c)，见[录音与回填](licenses/hex-runtime.md)、[词典](licenses/hex-vocab.md)、[文本处理与评测](licenses/hex-quality.md)的 MIT 声明。
- 应用依赖版本见 [pnpm 锁文件](../app/pnpm-lock.yaml) 和 [Cargo 锁文件](../app/src-tauri/Cargo.lock)。两份 GGUF 的上游模型卡标注 Apache-2.0，模型、推理引擎和 NVIDIA 组件的使用和再分发仍需遵循各自条款。
