# 山谷 Valley · 给执行方的硬规则

先读完这一页再动手。这里每一条都来自真实翻车：2026-12-10 之前有执行方改错了一大片，用户很生气。
现行的已定决定记在 `docs/decisions.md`，本文只管「怎么干活」。（旧的 `plan.md` 已过时，用户 2026-12-15 删除，不要恢复。）和 `docs/decisions.md` 冲突时，以用户在对话里最新说的为准，然后把两份文档改一致。

## 1. 组件：统一用自研 Alight 组件库（2026-12-23 切换）

- 界面交互控件统一使用自研的 **`@alightjs/core@0.1.1` + `@alightjs/react@0.1.1`**（[lingcang728/Alight](https://github.com/lingcang728/Alight)，2026-12-23 替代原 2 万行 WebGL `liquid-glass` 与 `@ui-sdk/*`）。
- 切换器用 `SegmentTrack`（支持按住拖动，快切零回弹飞跳），开关用 `GlassSwitch`（支持点按和拖动），问号说明用 `GlassPopover`（从按钮原位形变长出、下拉抓手或 Esc 原路缩回），下拉菜单用 `GlassMenu`（支持按住拖选释放），弹窗用 `ModalDialog`（「从哪来回哪去」折返飞行），数字变化用 `RollingNumber`，设置页左右翻滚大卡片用 `@alightjs/react/experimental` 的 `CardDeck`（仅 Coverflow，隐藏 Wallet 纵向卡叠，居中展开零重影），换主题用 `revealTheme`（连切即时中断并从新目标按钮中心起圆），应用启动挂载 `installMotionInterrupt()` 与 `installGlassTips()`。
- **不许**引入别的重型 UI 库（shadcn、MUI、Radix 直用、Headless UI 等）；组件库缺的薄容器（如 `Row`、`Tag`、`TextInput`、`ActionButton`、`Toast`）收在 `app/src/pages/ui.tsx` 与 `app/src/components/Toast.tsx`，样式消费 `--al-*` 与 `@theme` token。
- 图标统一用已装好的 `@hugeicons/core-free-icons`，通过 `app/src/components/AlightIcons.tsx` 注入 Alight `IconProvider`。不用 emoji 当图标。

## 2. 界面规矩（2026-12-23 Bento 视觉与核心升级定稿）

- **CSS 层叠纪律（强制）**：`app/src/styles.css` 显式声明 `@layer theme, base, components, utilities;`，`@import '@alightjs/core/styles.css' layer(components);` 与所有自定义组件样式（`.card` / `.well` / `.list` / `.valley-*` / `.capsule-*`）全部置于 `@layer components` 内，确保 Tailwind `@layer utilities` 始终优先级更高，禁止未分层规则吞掉工具类。
- **开阔画布 + Bento 独立分卡**：顶部居中悬浮五项玻璃导航 `洞察` / `历史` / `纪要` / `词典` / `设置`（`SegmentTrack variant="glass"`），滚动时内容卡片自然从顶栏毛玻璃背后穿过；全站统一采用「开阔画布 + Bento 独立分卡组」，不再用单张 1060px 大白板套娃。
  - **洞察（默认首页）**：4 张独立核心指标卡（`StatCard` + `display-num` `RollingNumber`）+ 年度活跃热力图独立卡 + 近 30 天字数 / DeepSeek 花费双栏 Bento 卡；「Typeless 对比实验室」检测到本机安装 Typeless 时默认展开、未安装时默认收起（手动切换后持久化 `valley.insights.labOpen.v3`）。
  - **历史**：单行工具栏（搜索 + **双录实验室**开关）+ **按日分组 Bento 卡片** + `IntersectionObserver` 流式无限滚动（每批 24 条）；双录统计条内置单一可拖动 `SegmentTrack`（`双录` ↔ `需关注`），其余归因统计、同步 Typeless 与复制给 Agent 收进「双录实验室」抽屉；展开详情精简为原文/整理稿、精简摘要与底层元信息三层。
  - **纪要**：录音 / 导入 / 回顾听写一行工具，下面是纪要卡片；点开是总结卡加图文块，可切到转写、点句子听原声。图文块在 `intelligent-ui/` 的沙箱里画，`lucide` 只许它用。历史页里另有 `听写` / `剪贴板` / `手机` 切换，`手机` 页收分享来的文件、翻手机相册。
  - **词典**：单一 `words.json` 免重启热更新工作台——界面统一为 `我的词库`（全部条目统一支持行内增删别名、改名与真删除，48 条分批加载 + 单一按需编辑器）、`语境提示组`（可视化热改）、`已忽略`；没有「待确认」，改词学习不需要用户点确认。
  - **设置**：保留 3D 左右翻滚大卡片（`CardDeck` `defaultLayout="cover"`，`flightHost={() => document.body}`，全部 5 卡统一 `narrow: true` 居中展开，移除旧 `data-deck-preopen` 补丁），**隐藏 Wallet 纵向卡叠**（`.al-deck-unbox { display: none; }`），覆盖 5 张大卡（`模式与模型`、`快捷键与悬浮球`、`麦克风`、`胶囊预览`、`系统与关于`）；表面摘要与点开内容一致，`胶囊预览` 封面自动 6 态轮播（含 6 段进度条），展开后使用 `SegmentTrack variant="glass"` 切换预览。
  - 顶栏左边是山谷图标 + 「山谷」字标，右边是浅色 / 深色 / 跟随系统三档 `SegmentTrack iconOnly`。切页舞台禁止全屏 `filter: blur()` 动画并保留已访问页面挂载以消除切页卡顿。
- **双主题配色（「晨雾青谷 & 沉稳岩灰」）**：浅色为温润青瓷绿 `#2c8a68`（画布 `#f3f6f4`，不过艳不发沉，图表悬停保持蓝/绿主色不发黑）；深色为沉稳哑光岩灰三层（`#171a1c` → `#1e2226` → `#262b30` + 深松青绿低饱和强调 `--al-accent: #2c7a5f` / `--al-cap-ink: #57a688`），**深色主按钮与选中态统一采用深松青绿低饱和样式（禁止刺眼荧光薄荷绿）**；历史与词典条目采用立体 `.item-card`（禁止非整数 `scale` 防止文字模糊、无刺眼绿框），`GlassMenu` 下拉菜单使用高透真磨砂 `backdrop-filter: blur(30px)` 并保持选中项左对齐高亮。
- **统一 6 阶字号与按钮等高**：Tailwind `--text-*` 与 Alight `--al-fs-*` 严格同步（`13 / 13.5 / 15 / 15.5 / 18 / 26px`），最小 13px，正文 15px；按钮统一走 `ActionButton`（`.valley-btn`），`sm` 严格 `32px`、`md` 严格 `36px`。
- **不铺小字**。行下面不写灰色说明；需要解释的进右侧问号（`Help` → Alight `GlassPopover`）。
- **固定开启、用户改不了的开关不要展示**。
- **胶囊与结果卡**：录音胶囊左边深色 ×、右边纯白 ✓ 是定稿，不要动。中间从左往右由深石墨经雾银渐变到纯白（OKLAB 渐变，零 WebGL，无实时文字、无外发光）；「整理中」左端深石墨承接 ×、右端纯白承接 ✓、中间宽阔亮雾白让 `••• 整理中` 严格居中，左右按钮全程 100% 不透明不发灰不变透镜；拖动胶囊时 `overlay_move` 保持 Typeless 跟录小圆点宽度（`316px`）。无输入框 / 切窗时的结果卡使用简短文案（`窗口已切换 · 已复制` 等）及一体化 28px 扁平三按钮（`展开` / `复制` / `×`）。手动改词自动学词触发时，胶囊弹出 `已将 X 改为 Y` 与一键 `撤销` 按钮。
- **悬浮球**：快速左右或上下大幅晃动鼠标三个来回呼出（设置 → 快捷键与悬浮球里可关，默认开），球出现在当前屏幕正中央；点球开始录音，再点完成，右键取消；球和键盘胶囊都能按住拖动；山谷正在处理上一段录音时不呼出。细节见 `docs/decisions.md`「悬浮球」。
- 颜色、字号只用 `app/src/styles.css` 里 `@theme` 与 `--al-*` token，页面里不写裸色值（设置页「胶囊预览」假桌面背景是唯一例外）。

## 3. 改之前先看，改之后要验

- 先读 `docs/decisions.md`（已定的决定）。里面的决定不许擅自推翻，要改先问用户。
- 修 bug 追到让它发生的那一层，不在表面打补丁。例：快捷键改不了，根因是设置窗口在前台时键盘钩子收不到按键，修法是网页和钩子两路一起录（`app/src/lib/hotkey.ts`），而不是加长超时。
- 删 > 改 > 加。新加的东西说清楚为什么不能删。
- 验收要在用户真实入口上做：运行 `powershell -NoProfile -ExecutionPolicy Bypass -File scripts/valley-ops.ps1 ship` 过门禁、构建并拷贝到 `app/release/valley.exe`，核对 `cargo-target`、`app/release/valley.exe`、桌面快捷方式「山谷 Valley」三处 SHA-256 一致且实际进程已启动，不是只看 `pnpm dev`。浏览器预览里麦克风和全局热键都不可用，不能拿它证明录音或热键好了。
- 收尾分开写：已验证 / 推断 / 没验证。没测过的不要写成“已完成”。

## 4. 目录

| 位置 | 内容 | 能不能动 |
| --- | --- | --- |
| `docs/decisions.md` | 现行已定决定（短）：模式分工、ASR、学词、评测指标 | 改了就要和代码一致 |
| `AGENTS.md` | 本文 | 用户同意后改 |
| `app/` | Tauri 2 + React 设置窗口和胶囊；`src-tauri/` 是 Rust 常驻核心；`src-tauri/valley-text/` 是文字处理包（识别之后、交付之前，不许依赖 Tauri、`windows`、全局单例）；`src-tauri/valley-store/` 是跨端共享数据层（`history.sqlite3`、统计查询、`words.json` 与局域网直连同步，不依赖 Tauri / Windows / 全局单例） | 正常开发 |
| `android/` | 安卓端原生 View 应用与 Rust JNI 核心（`android/core/`），复用 `valley-text` 与 `valley-store`，本地跑 Cohere Transcribe 2.0；山谷键盘在 `ime/`（自研九键引擎，Rust，`scripts/build-ime.ps1` 编译并打包词库），跑在独立的 `:ime` 进程 | 正常开发 |
| `app/src/components/` | `AlightIcons.tsx`（Alight 图标桥）与 `Toast.tsx`（轻量通知）；原 `liquid-glass/` 已于 2026-12-23 删除改用 `@alightjs/core` + `@alightjs/react` | 正常开发 |
| `app/src/intelligent-ui/` | 纪要图文块的画法，从 Taplog 搬来（MIT），改动时记得对照上游 | 正常开发 |
| `app/src-tauri/src/minutes/`、`prompts/minutes/` | 录音纪要和听写回顾：录音、切段、写作、提示词 | 正常开发 |
| `app/src/data/seed-aliases.json` | 新装时的默认别名和语境词组 | 生效词典在数据目录的 `words.json`（`%APPDATA%\local.valley.voice\`，改后免重启热生效）。仓库公开，个人词典原件、听写历史和使用统计只放本机 `eval/corpus/`，不进 git |
| `runtime/` | 识别运行库和模型（`transcribe.cpp/`，约 3.5 GB；本地润色的 `llama.cpp/`、`polish/` 2026-12-15 已删） | 不提交、不删；程序按 `runtime/` 找它们，可用 `VALLEY_ASSETS` 覆盖 |
| `eval/` | 评测脚本；`eval/data/` 是 SpeechIO 测试音频（约 1.5 GB），`eval/corpus/` 是本人语料和 bench_ls200（2026-12-15 从 `G:\ValleyCorpus` 搬来，不进 git），`eval/results/` 是结果 | 脚本可改，数据不删 |
| `icons/` | 品牌图标 PNG（深色、浅色、多尺寸）。程序实际用的在 `app/public/` 和 `app/src-tauri/icons/` | 换图标时三处一起换 |

不要再往项目根目录放调研、拆解、聊天记录、下载原件这类文档；和项目无关的材料不进这个文件夹。

## 5. 这台机器的限制

- 显存 8 GB：只常驻识别模型（约 1.7 GB），整理走云端。不要再往显卡上加本地润色模型。
- 中文路径用 Python / Node 的文件接口读写，PowerShell 管道容易把中文弄乱。
- （2027-01-01 已根治 8845H 高频 L3 ECC 断电并实测并发满载通过，旧的「一次只跑一件重活」与视频单帧/限核禁令已解除；唯一硬件铁律为保持关睿频、不切狂暴模式。）

## 6. 常用命令

```
cd app
pnpm dev                     # 网页预览 http://localhost:5178（没有麦克风、没有全局热键）
pnpm build                   # 类型检查 + 打包前端
pnpm check                   # 词典分拣和别名替换的回归检查
cd src-tauri && cargo test --release --lib -p valley -p valley-text -p valley-store   # Rust 单测（桌面核心、文字处理、共享存储三个包都要测）
python -I ../../eval/golden.py check   # 黄金回放：18 条忠实成品逐字比对
powershell -NoProfile -ExecutionPolicy Bypass -File ../scripts/valley-ops.ps1 ship   # 门禁 + 出正式版 + 三处 SHA-256 核对 + 重启验证
powershell -NoProfile -ExecutionPolicy Bypass -File ../scripts/valley-ops.ps1 audit-dict   # 词典脏词体检
powershell -NoProfile -ExecutionPolicy Bypass -File ../scripts/valley-ops.ps1 brief   # 近期双录与交付健康摘要
python -I ../eval/long_ab.py report v7 v8   # 长口述整理的新旧对照（run / judge / report / blind，用法见文件头）
python -I ../eval/run_eval.py --per-set 150    # 识别评测
```
