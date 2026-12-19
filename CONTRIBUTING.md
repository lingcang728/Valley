# 从源码构建

Windows x64，需要 Rust MSVC、Visual Studio C++ 生成工具、Windows SDK、WebView2、Node.js 24 和 pnpm。在仓库根目录按顺序执行。

```powershell
Set-Location app
pnpm install --frozen-lockfile
pnpm check
pnpm build
Set-Location src-tauri
cargo test --locked --release --lib -p valley -p valley-text -- --test-threads=1
Set-Location ..
pnpm exec tauri build --bundles nsis
```

安装生成的 EXE 后，按 [README](README.md) 下载识别组件。也可从仓库根目录运行 `node scripts/runtime.mjs --list` 查看固定来源，`--download` 准备源码版运行库及模型。自定义构建目录可将 `VALLEY_ASSETS` 指到准备好的 `runtime`。

| 目录 | 用途 |
| --- | --- |
| `app/src/pages/`、`app/src/capsule/` | 设置窗口、录音条和悬浮球 |
| `app/src-tauri/src/` | 麦克风、推理进程、Windows 快捷键和交付 |
| `app/src-tauri/src/models/`、`scripts/` | 模型下载、引擎安装及校验 |
| `app/src-tauri/src/typeless/` | 本机历史导入、跟录与并排演示 |
| `app/src-tauri/valley-text/` | 文本规范化、词典、候选词、整理请求和保护规则 |

用合成示例提交回归测试。请勿提交个人词典、音频、密钥、历史数据库或诊断文件。保持 `liquid-glass` 上游目录原样，通过属性和样式类使用组件。`pnpm dev` 只能预览前端。麦克风、快捷键和交付要在正式桌面程序中验证。
