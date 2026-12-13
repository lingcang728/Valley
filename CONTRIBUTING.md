# 参与开发

请先完成 [Windows 构建环境](README.md#从源码安装)的准备。常规测试使用合成示例，不要求麦克风、外部模型或语音数据集。

在仓库根目录打开 PowerShell，依次运行以下命令。

```powershell
Set-Location app
pnpm install --frozen-lockfile
pnpm check
pnpm build
Set-Location src-tauri
cargo test --locked --release --lib
```

在 `app/` 运行 `pnpm dev` 可预览前端。需要验证全局快捷键、录音、悬浮球和回填时，使用 `pnpm exec tauri dev` 或构建桌面程序。单纯的浏览器预览无法验证这些行为。

## 代码结构

| 位置 | 职责 |
| --- | --- |
| `app/src/pages/` | 听写、词典和设置页面 |
| `app/src/capsule/` | 录音胶囊、悬浮球、结果条和波纹 |
| `app/src/data/` | 通用示例词典和拼写别名。请勿加入个人词典导出。 |
| `app/src-tauri/src/lib.rs` | 会话状态、取消和结果交付 |
| `app/src-tauri/src/win.rs` | 快捷键、窗口定位、焦点和选区验证 |
| `app/src-tauri/src/audio.rs`、`engine.rs` | 采集、切段和识别子进程 |
| `app/src-tauri/src/polish.rs`、`context.rs` | 整理、改写、候选提取和文本保护 |
| `app/src-tauri/src/dict.rs`、`learn.rs` | 词典匹配和纠错学习 |

修改交互时请说明如何复现，区分自动测试和真实桌面验证。请使用示例文本，并在提交前检查暂存文件。不要提交本地模型、音频、日志、密钥或私人词条。第三方组件 `liquid-glass` 保持上游原样，调整界面请使用组件属性和样式类。
