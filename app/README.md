# 山谷 Valley · app

Tauri 2 常驻程序：`src-tauri/` 是 Rust 核心（热键、录音、识别、云端整理、粘贴、学词），`src/` 是设置窗口和胶囊的网页界面。动手前先读根目录的 `AGENTS.md`。

```
pnpm install
pnpm dev                        # 网页预览 http://localhost:5178（没有麦克风、没有全局热键）
pnpm check                      # 词典分拣与别名替换的回归检查
pnpm triage                     # 命令行打印 252 条词典的分拣结果
pnpm exec tauri build --no-bundle  # 出 release 版 valley.exe
```

| 位置 | 内容 |
| --- | --- |
| `src/components/liquid-glass/` | [bilalgursen/liquid-glass](https://github.com/bilalgursen/liquid-glass) 原样拷入（MIT）。**不许改**，只用 props 和 className |
| `src/App.tsx` | 顶栏和三页导航：听写 / 词典 / 设置 |
| `src/pages/Dictation.tsx` | 两种模式（忠实听写 / 整理）、快捷键、麦克风与轻声测试；模式卡进「洞察」`Insights.tsx` 和「历史记录」`History.tsx` |
| `src/pages/Dictionary.tsx` | 学词、试一句、词条分拣 |
| `src/pages/Settings.tsx` | 胶囊预览、关于 |
| `src/pages/deck.tsx` | 听写、词典两页的卡叠（coverflow） |
| `src/pages/ui.tsx` | 面板、行、问号说明、标签这些普通元素 |
| `src/capsule/` | 录音胶囊：左 ×、中间波形、右 ✓ |
| `src/lib/hotkey.ts` | 改快捷键：网页按键和后端键盘钩子两路一起录 |
| `src/lib/level.ts` | 自适应电平（和 `src-tauri/src/audio.rs` 同一套算法）、轻声测试 |
| `src/lib/triage.ts`、`dictSync.ts` | 词典分拣、同步给后端（别名替换在 Rust 的 `dict.rs`） |
| `src/data/` | Typeless 词典原件（不改）和 `seed-aliases.json`（内置别名和语境词组的默认值；生效的是数据目录的 `vocab.json`，新的写歪写法加那里） |
