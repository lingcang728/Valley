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
| `app/src-tauri/src/models.rs`、`scripts/models.json` | 应用内模型检查、下载与固定版本清单 |

修改交互时请说明如何复现，区分自动测试和真实桌面验证。请使用示例文本，并在提交前检查暂存文件。不要提交本地模型、音频、日志、密钥或私人词条。第三方组件 `liquid-glass` 保持上游原样，调整界面请使用组件属性和样式类。

## 文本回归与听写对照

在仓库根目录运行 `node scripts/quality-eval.mjs`，默认读取[合成用例](app/src-tauri/tests/fixtures/quality.json)。也可以运行 `node scripts/quality-eval.mjs 路径\corpus.json`，按相同结构使用自己的本地测试集，不要将私人数据加入仓库。

脚本通过 Rust 测试比较规则、词典和排版前后的文字。字符错误率按 Unicode 字符严格计算，区分大小写、空白和标点。检查预期术语、干扰样本误改和应保持不变的句子。耗时只覆盖预热后的文本处理，**不能当作模型识别准确率或从松键到写入的延迟**。

- 要定位真实听写的问题，点「听写 → 诊断 → 只看下一条」，在记事本用无敏感信息的短句测试。分别检查识别原文、规则与词典、最终结果，不要默认打开[文件诊断](docs/privacy.md)。
- 实验性停顿切段默认关闭。启动桌面程序前在 PowerShell 设置 `$env:VALLEY_PAUSE_SEGMENTS = '1'` 可以试用。每段满 5 秒后尝试在约 660 毫秒的停顿处分段，满 18 秒后阈值缩短为 480 毫秒。它不打开常驻麦克风，也不是模型原生流式识别。比较时用相同的轻声、长句和停顿样本，核对接缝有无漏字或重复。退出进程后在新终端不设置该变量即可回到默认行为。

识别进程启动时会做预热。空闲至少 120 秒后，在下一次开始录音时用合成波形再次预热。文件诊断中的 `last_asr_warm_ms` 是最近一次预热耗时（首次含模型启动），不能当作每次听写的耗时。

## 更新 README 图片和视频

[录制脚本](docs/scripts/capture.py)只读构建好的前端。需要 Windows、Microsoft Edge、Python（验证环境为 3.14，Playwright 1.64.1）和支持 H.264、GIF 的 FFmpeg。无需 Tauri、模型或真实麦克风。在仓库根目录运行：

```powershell
Set-Location app
pnpm build
Set-Location ..
python docs/scripts/capture.py
```

输出在 `dist/docs-media/`。脚本启动隔离的无界面 Edge，只从 `app/dist/` 提供页面，不读取浏览器个人资料、系统剪贴板或桌面。麦克风使用合成测试信号，词典使用仓库示例，胶囊使用「设置」页自带预览。视频记录浏览器中的真实前端交互。`models.png` 和 `comparison.png` 使用只读的模拟桌面接口，分别展示准备好引擎但尚未下载权重的设置页，以及默认关闭的诊断卡片。不触发真实下载，也不填入虚构的听写结果。

更新文档前请解码检查录屏，检查裁切、字体和页面状态，再把选用的文件复制到 `docs/media/`。录屏不验证 Windows 快捷键、识别、插件调用、下载或回填。不要提交临时音频、用户配置或其他本地录屏。
