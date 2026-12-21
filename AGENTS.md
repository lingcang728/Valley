# 山谷 Valley · 给执行方的硬规则

先读完这一页再动手。这里每一条都来自真实翻车：2026-12-10 之前有执行方改错了一大片，用户很生气。
现行的已定决定记在 `docs/decisions.md`，本文只管「怎么干活」。（旧的 `plan.md` 已过时，用户 2026-12-15 删除，不要恢复。）和 `docs/decisions.md` 冲突时，以用户在对话里最新说的为准，然后把两份文档改一致。

## 1. 组件：只许用玻璃组件库，一个字都不许改

- 界面控件**只能**用 `app/src/components/liquid-glass/`，它是 [bilalgursen/liquid-glass](https://github.com/bilalgursen/liquid-glass) 原样拷进来的（MIT）。
- **不许改这个目录里的任何文件**：不改源码、不改样式、不改默认值、不“顺手修 bug”、不删没用到的文件。2026-12-10 已逐个文件和 GitHub 原库核对过，没有本地改动。
- 要升级：从原库整个目录重新拷一遍覆盖，不挑着拷单个文件。升级后核对一遍，在 `docs/decisions.md` 记下日期和原库提交号。
- 只能通过 props 和 `className` 用它。按钮用 `GlassButton`，切换用 `GlassTabs`，开关用 `controls/Switch`，菜单用 `glass-menu`，问号说明用 `glass-popover`，卡片浮层用 `GlassCard`，胶囊用 `GlassButtonGroup`。
- **不许**自己另写一套按钮、开关、下拉、分段控件、弹窗，也不许引入别的 UI 库（shadcn、MUI、Radix 直用、Headless UI 等）。组件库缺的东西先问用户。
- 面板（`.card`）、行（`Row`）、标签（`Tag`）是普通元素，在 `app/src/pages/ui.tsx`。玻璃只给控件和浮在上层的东西，普通卡片不加模糊。
- 图标只用已经装好的 `@hugeicons/core-free-icons`（组件库自己也用它）。不用 emoji 当图标。

## 2. 界面规矩（用户 2026-12-10 定，2026-12-11 修订）

- **顶部导航，三项**：听写 / 词典 / 设置，放在顶栏正中的 `GlassTabs` 里（照 ZeppBridge 的悬浮顶栏）。不要改回左侧侧栏，不要加第四项；新内容进页面里，不占导航位。
  - 听写 = 模式、快捷键、麦克风（含 Relay 和轻声测试）。模式卡右上角进二级页「洞察」和「历史记录」（返回键回卡叠，不占导航位）。
  - 词典 = 待确认（手动添加 + 历史导入待分拣，一张卡，已移除后台自动学词开关）、词条（含收到的、已忽略）、试一句。历史页双录对照支持一键「收词」。
  - 设置 = 胶囊预览、关于。
  - 听写（3 张卡）与词典（3 张卡）是等高垂直居中的卡叠（`app/src/pages/deck.tsx` + `app/src/lib/coverflow.ts`，照搬 ZeppBridge 设置页的 coverflow）：所有卡统一高度、顶底齐平，正中一张正对人，左右紧邻侧转 46°、100% 不透明加同色调遮罩暗化，超过 ±1 格在过首尾接缝前平滑淡隐避免瞬移与露脚；左右拖（卡上除按钮、开关、输入框等控件外任意处横向拖超过 6px 即可翻卡，纵向拖交给列表滚动）/ 滚轮 / ← → / 点侧卡 / 底下玻璃胶囊的箭头翻，首尾相接。**不展开**：所有真玻璃控件常驻挂载，不在翻卡起止时卸载切换静态壳，翻卡零闪烁；换页用 View Transition 只对内容区做约 150ms 淡变（等新页可见玻璃画完再淡出旧页，顶栏实时滑动、不闪白屏）；没有开场动画；翻卡胶囊固定在窗口底部；卡片标题左边不放圆形小图标；卡上文字默认禁选（仅输入框与「试一句」结果可选）。
  - **设置页（2 张卡：胶囊预览、关于）不用卡叠**：直接等高并排居中两列展示（窄屏自动纵向排布），不倾斜、不需要底部翻卡胶囊。
  - 顶栏左边只有「山谷」两个字（原生标题栏已经有图标，不再放大图标），右边是浅色 / 深色 / 跟随系统三个图标。
- **深色模式与换主题**：深色模式是中性石墨灰（背景约 `#161718`、卡片约 `#1f2022`、行/输入框/空状态块约 `#27292b`，山谷绿仅用于强调处），侧卡保持不透明加同色调遮罩暗化；换主题整屏 200ms 同步淡变（等玻璃重采样完成后再淡变，系统主题变化同步生效）。
- **不铺小字**。行下面不写灰色说明。确实要解释的，放进行右边的问号（`Help`，直接挂在标题旁、不用 portal，不闪烁，点开是玻璃浮层）。左下角那种“本地运行 · 未联网”状态字已删，不要加回来。
- **固定开启、用户改不了的开关不要展示**（以前“交付”里那几个灰掉的开关就是反例）。
- **胶囊**：左边深色 ×、右边白色 ✓ 是定稿，不要动。中间从左往右由深色渐变到白色（底层渐变 + `GlassButtonGroup material="clear"` 折射，不改组件库），波形颜色随底色由浅到深。**胶囊下面不显示实时文字**（Cohere 不支持流式，分段出来的半句话会误导），不要加回来。胶囊里不加发光、描边光环。
- **悬浮球**：快速左右或上下大幅晃动鼠标三个来回呼出（设置 → 听写里可关，默认开），球出现在当前屏幕正中央；点球开始录音，再点完成，右键取消；球和键盘胶囊都能按住拖动；山谷正在处理上一段录音时不呼出。细节见 `docs/decisions.md`「悬浮球」。
- 颜色、字号只用 `app/src/styles.css` 里 `@theme` 的 token，页面里不写裸色值（设置页那块假桌面背景是唯一例外）。字号最小 13px，正文 15px。
- 参考：ZeppBridge 的 `docs/development/ui-guidelines.zh-CN.md`（顶栏、一种卡片材质、胶囊选项、说明进 aria/问号），Open Design 的 `G:\Opendesign\craft\anti-ai-slop.md`（不用默认靛紫、不编造数字、不写占位文案）。

## 3. 改之前先看，改之后要验

- 先读 `docs/decisions.md`（已定的决定）。里面的决定不许擅自推翻，要改先问用户。
- 修 bug 追到让它发生的那一层，不在表面打补丁。例：快捷键改不了，根因是设置窗口在前台时键盘钩子收不到按键，修法是网页和钩子两路一起录（`app/src/lib/hotkey.ts`），而不是加长超时。
- 删 > 改 > 加。新加的东西说清楚为什么不能删。
- 验收要在用户真实入口上做：运行 `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/valley-ops.ps1 ship` 串行过门禁、构建并拷贝到 `app/release/valley.exe`，核对 `cargo-target`、`app/release/valley.exe`、桌面快捷方式「山谷 Valley」三处 SHA-256 一致且实际进程已启动，不是只看 `pnpm dev`。浏览器预览里麦克风和全局热键都不可用，不能拿它证明录音或热键好了。
- 收尾分开写：已验证 / 推断 / 没验证。没测过的不要写成“已完成”。

## 4. 目录

| 位置 | 内容 | 能不能动 |
| --- | --- | --- |
| `docs/decisions.md` | 现行已定决定（短）：模式分工、ASR、学词、评测指标 | 改了就要和代码一致 |
| `AGENTS.md` | 本文 | 用户同意后改 |
| `app/` | Tauri 2 + React 设置窗口和胶囊；`src-tauri/` 是 Rust 常驻核心；`src-tauri/valley-text/` 是文字处理包（识别之后、交付之前，不许依赖 Tauri、`windows`、全局单例） | 正常开发 |
| `app/src/components/liquid-glass/` | 玻璃组件库原样拷贝 | **不许改** |
| `app/src/data/typeless-dictionary.json` | 旧词典原件 | 不改；新的写歪写法加到数据目录的 `vocab.json`（`%APPDATA%\local.valley.voice\`，重启山谷生效）；同目录的 `seed-aliases.json` 只是新装时的默认值 |
| `runtime/` | 识别运行库和模型（`transcribe.cpp/`，约 3.5 GB；本地润色的 `llama.cpp/`、`polish/` 2026-12-15 已删） | 不提交、不删；程序按 `runtime/` 找它们，可用 `VALLEY_ASSETS` 覆盖 |
| `eval/` | 评测脚本；`eval/data/` 是 SpeechIO 测试音频（约 1.5 GB），`eval/corpus/` 是本人语料和 bench_ls200（2026-12-15 从 `G:\ValleyCorpus` 搬来，不进 git），`eval/results/` 是结果 | 脚本可改，数据不删 |
| `icons/` | 品牌图标 PNG（深色、浅色、多尺寸）。程序实际用的在 `app/public/` 和 `app/src-tauri/icons/` | 换图标时三处一起换 |

不要再往项目根目录放调研、拆解、聊天记录、下载原件这类文档；和项目无关的材料不进这个文件夹。

## 5. 这台机器的限制

- **一次只跑一件重活**：编译、模型推理、评测、视频处理不要并行。2026-12-10 叠加负载时机器直接断电过。
- 不做视频全帧解码、不做硬字幕 OCR。看视频只抽单帧（CPU 软解，`-ss` 在 `-i` 前，`-frames:v 1`，`-threads 2`）。
- 显存 8 GB：只常驻识别模型（约 1.7 GB），整理走云端。不要再往显卡上加本地润色模型。
- 中文路径用 Python / Node 的文件接口读写，PowerShell 管道容易把中文弄乱。

## 6. 常用命令

```
cd app
pnpm dev                     # 网页预览 http://localhost:5178（没有麦克风、没有全局热键）
pnpm build                   # 类型检查 + 打包前端
pnpm check                   # 词典分拣和别名替换的回归检查
cd src-tauri && cargo test --release --lib -p valley -p valley-text   # Rust 单测（文本规则、拼音提示、熔断、分段；两个包都要测）
python -I ../../eval/golden.py check   # 黄金回放：18 条忠实成品逐字比对（重活，会加载识别模型）
powershell -NoProfile -ExecutionPolicy Bypass -File ../scripts/valley-ops.ps1 ship   # 串行门禁 + 出正式版 + 三处 SHA-256 核对 + 重启验证
powershell -NoProfile -ExecutionPolicy Bypass -File ../scripts/valley-ops.ps1 audit-dict   # 词典脏词体检
powershell -NoProfile -ExecutionPolicy Bypass -File ../scripts/valley-ops.ps1 brief   # 近期双录与交付健康摘要
python -I ../eval/run_eval.py --per-set 150    # 识别评测（重活，单独跑）
```
