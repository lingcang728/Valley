# 运行库与模型

下列命令在仓库根目录运行，使用 Node.js 24 和 Windows 自带的 curl、tar。脚本只向项目的 `runtime/` 写入文件，不安装系统服务，也不修改 PATH。

| 命令 | 作用 |
| --- | --- |
| `node scripts/runtime.mjs --list --polish` | 列出全部上游文件的 SHA-256 和下载地址，不联网。 |
| `node scripts/runtime.mjs --download` | 准备本地识别需要的 DLL 和 Cohere 权重。 |
| `node scripts/runtime.mjs --download --polish` | 同时准备自然整理和选区改写。 |
| `node scripts/runtime.mjs --check` | 检查识别所需的关键文件和权重哈希。 |
| `node scripts/runtime.mjs --check --polish` | 也检查可选模型和服务程序。 |

新下载的压缩包先校验哈希，再解压。脚本复用已存在的 DLL 和 EXE，不逐一校验它们，也不会自动覆盖其他版本的模型。请从干净目录开始。如果已有不同版本，请先备份再替换，避免混用不同版本的 DLL。

## 手动准备

可以用浏览器从以下来源下载文件，再按下方目录放置。解压时保留相关许可证。两个引擎各自使用独立目录，不要合并同名 DLL。

| 用途 | 来源和所需文件 |
| --- | --- |
| 识别引擎 | [transcribe.cpp v0.6.0](https://github.com/handy-computer/transcribe.cpp/releases/tag/v0.6.0) 的 `transcribe-native-0.6.0-windows-x86_64-cuda.tar.gz`。将含 `transcribe.dll` 的目录中的所有 DLL 放入识别引擎目录。 |
| CUDA 依赖 | [NVIDIA CUDA Runtime 12.8.90](https://pypi.org/project/nvidia-cuda-runtime-cu12/12.8.90/#files) 和 [cuBLAS 12.8.4.1](https://pypi.org/project/nvidia-cublas-cu12/12.8.4.1/#files) 的 `win_amd64.whl`。按 ZIP 解压，把两个包中 `bin/` 下的 DLL 放在 `transcribe.dll` 旁。无需安装 Python。 |
| 中文识别模型 | [Cohere Transcribe 2.0 混合量化](https://huggingface.co/devopsfortunato/cohere-transcribe-2.0-GGUF/tree/6116912e38eeb11eca8382fa44f57417b4bddfa2) 的 `cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf`，对应[原始模型](https://huggingface.co/CohereLabs/cohere-transcribe-2.0)。 |
| 可选文字引擎 | [llama.cpp b13171](https://github.com/ggml-org/llama.cpp/releases/tag/b13171) 中的 `llama-b13171-bin-win-cuda-12.4-x64.zip` 和 `cudart-llama-bin-win-cuda-12.4-x64.zip`。把两个压缩包里的 EXE 和 DLL 放入同一个 `llama.cpp/bin/` 目录。 |
| 可选文字模型 | [Unsloth Qwen3.5-4B GGUF](https://huggingface.co/unsloth/Qwen3.5-4B-GGUF/tree/e87f176479d0855a907a41277aca2f8ee7a09523) 的 `Qwen3.5-4B-Q4_K_M.gguf`，对应[原始模型](https://huggingface.co/Qwen/Qwen3.5-4B)。 |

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

程序依次查找 `VALLEY_ASSETS` 指定的目录、可执行文件旁的 `runtime/`、编译时仓库根目录下的 `runtime/`。环境变量如需设置，应指向完整的运行库根目录。下载脚本始终在当前源码仓库内准备文件。

## 排查

- **找不到识别引擎**　检查是否多解压了一层目录。将模型文件改名不能转换它的格式。
- **无法加载 DLL 或 CUDA**　核对 NVIDIA 驱动、Windows x64 架构、Microsoft Visual C++ 运行库和上述 DLL 是否齐全。该版本没有自动 CPU 回退。
- **自然整理未启动**　检查可选文件及可用显存。只装基本识别组件时仍可使用忠实听写。
- **下载中断**　重新运行相同命令，或使用 `--list` 中的地址手动下载。可用 PowerShell 的 `Get-FileHash -Algorithm SHA256` 核对文件。

## 第三方许可

仓库中的 [liquid-glass](https://github.com/bilalgursen/liquid-glass) 保留[上游 MIT 许可](../app/src/components/liquid-glass/LICENSE)。应用依赖版本由 [pnpm 锁文件](../app/pnpm-lock.yaml) 和 [Cargo 锁文件](../app/src-tauri/Cargo.lock) 记录。模型、推理引擎和 NVIDIA 组件从各自的上游获取，使用和再分发请遵循相应条款。
