# 山谷 Valley · 现行已定决定

只记现在生效的决定和定下它的日期。过时的整段删掉，不留历史（历史看 git）。界面和干活规矩在根目录 `AGENTS.md`。

## 目标

完全替代 Typeless：识别在本地（Cohere Transcribe 2.0），整理交给云端（DeepSeek）。本地大模型整理整套推翻（用户 2026-12-15 定）。

平台：不做移动端，只专注 Windows 桌面端（用户 2026-12-21 定）。以后可能适配 macOS（可考虑 Metal），现在不做。

## 识别与整理

| 项 | 决定 | 日期 |
| --- | --- | --- |
| 两种模式 | 只留「忠实听写」（本地识别 + 词典替换，不联网）和「整理」（`mode = "deep"`，DeepSeek 整段整理，默认）。本地 Qwen + LoRA 整理、选区改写、停顿试算、`restore_terms` 全删，`runtime/polish`、`runtime/llama.cpp` 一并删除。旧配置里别的模式读的时候一律当「整理」。没配 API 或调用失败时用识别原文，胶囊提示原因。 | 2026-12-15 |
| ASR | 本地仅使用 Cohere Transcribe 2.0（Q8_0 / FFN Q4_K，transcribe.cpp，CUDA）。优先考虑单次听写延迟与技术词识别。比较模型时对齐录音、处理阶段和标点规则，分开报告整段识别耗时与松键到交付耗时。 | 2026-12-21 |
| 词典提示进识别 | 不向识别引擎传词表。专名用本地词典替换，整理模式额外提供 `<terms>`。 | 2026-12-21 |
| 长口述切段 | 切段时往前带 1.2 s（60 帧）重叠，拼接时用文本重叠去重（`text::drop_overlap`），防止切口处吞音节。 | 2026-12-15 |
| 整理的防护 | 云端整理只保留灾难熔断护栏 `guard::check_deep`（空输出/极端截断、失控膨胀、越界助手回复、内部标签泄漏、严重复读循环），2026-12-21 已彻底删除废弃的本地 4B 字面审讯严格护栏 `check` / `check_with_terms` 与 `--guard` 入口（净删 ~850 行），评测与生产完全统一。熔断退回且原文连续 ≥ 36 字无标点时，通过 `project_punctuation` 零幻觉投影断句标点保底；遇本机代理/TLS `BadRecordMac` 等瞬时网络断流时，等 180 ms 后建全新独立 `ureq::Agent` 自动重试 1 次（4xx 配置错不重试）。 | 2026-12-21 |
| 整理用哪家 | **只用 DeepSeek**（`deepseek-flash`，关思考），不做别家适配、不加别家兜底。2026-12-17 用真实提示词（系统提示 + 3 组示例，短句 / 长句带 6000 字屏幕）实测：Qwen 3.8 Flash、豆包 Seed 2.1 lite、GLM-5.3-Flash 每月都在 7～9 元（DeepSeek 约 8.6 元），成品差不多，DeepSeek 短句最快（0.64 s，缓存命中 0.02 元最便宜）；豆包 2.2 turbo 约 3 倍价、GLM-5-Turbo 约 5 倍价；豆包不关思考长句要 23～34 s。外部调研说的「便宜 6～13 倍」是拿旧版 qwen-flash 比的，不成立。 | 2026-12-17 |
| 显存 | 8 GB 上只常驻识别模型（满血约 1.7 GB），不再放润色模型。 | 2026-12-15 |

## 评测

- 集合：`bench_ls200`（200 条，长短各 100），语料在 `eval/corpus/`（不进 git）。参考稿是整理稿，不是逐字稿，所以绝对值偏高，只适合比相对好坏。
- 指标：`cer_core`（两边去口癖、去标点、数字归一后的字错率）、`term_recall`（参考稿里词典词和 3 字母以上英文词的命中率），与旧的 sim/cov 并列输出。`python -I eval/local_loop.py score` 只读已有 JSONL 重新打分；`asr-bench`（`--model` 换识别模型）走正式版代码（Rust `golden_replay`），`polish-bench` 走 `valley.exe --pipeline` 跑云端整理并记严格护栏原因。2026-12-16 起评测不再在 Python 里仿写切段、规范化、词典和护栏；`cer_core` 的归一是指标的一部分，冻结不追生产。
- 2026-12-15 基线（满血）：识别原文 cer_core 28.06 / term_recall 81.00；接 DeepSeek 整理 27.92 / 86.68，退回 7。

## 学词与收词（2026-12-21 修订）

- **砍掉后台 UIA 盯输入框自动学词**（推翻 2026-12-15「改一次直接生效」决定）：彻底删除 `app/src-tauri/src/learn.rs`（677 行），消除「改一次措辞/局部错配就永久污染全局词典」的误杀风险（如 `评测指标→benchmark`、`一代一代的→Intelligent`、`PTH→BTH`、`FID→爱发电`），已清理 `learned.json` 脏词（备份在 `backup-rethink-20261221`）。
- **人工确认收词闭环**：在「听写 → 模式 → 历史记录」的双录对照卡右上角点「收词」，自动提取双录差异短片段供点击填入，确认后调 `accept_suggestion` 入词典并支持撤销；词典页保留三卡 Coverflow，可在「待确认」手动添加。
- **松键交付跟随当前实时焦点**（2026-12-21 定）：录音中途切窗口不再判 `card:switched` 拒写；松键时以当前实时前台窗口为目标，是可编辑框就直接粘贴（剪贴板打开/写入带 3×25 ms 退避重试），密码框拦截，无输入框时先自动写入剪贴板（≤ 40 字弹 Toast，> 40 字弹带预览的结果卡，切进输入框直接 `Ctrl+V` 即可）。
- **历史 `pairs` 视图 B-Tree 范围索引**（2026-12-21 定）：`schema.sql` 为 `entries b` 增加 `b.started` 范围谓词（`PAIRS_VERSION = 4`），实库 588 对配对耗时从 45.3 秒降至 9.4 ms，结果集 100% 逐对等价。
- **Typeless 在后台跟录**（用户 2026-12-15 定：攒双录历史，以后模型改进有对照依据）：开着「保存听写历史」且本机装了 Typeless 时，两边共用说话键（山谷不注册 RegisterHotKey、钩子不吞说话键，鼠标宏一按两边都录）。Typeless 松键后约 7 秒才出结果（山谷约 2 秒），从山谷松键或取消起 30 秒 + 录音时长 1/10 内吞掉别的程序注入的 Ctrl+V（山谷没出字时放行，见「Typeless 跟录」），吞到一次后只再留 0.8 秒（`typeless::recording_ended`），否则你已经发送它又贴一遍。真人按的 Ctrl+V 和山谷自己的不受影响。不做老师换字。本机 Typeless 历史只读同步到历史页 / 洞察页（`sync_typeless`），不调它的私有接口。
- 键盘钩子照常认别的程序模拟的说话键（用户靠鼠标宏模拟 Ctrl+Alt 触发，2026-12-15 一度忽略模拟按键导致鼠标只能触发 Typeless，已撤回）；按下状态位图（`DOWN` / `RAW_DOWN`）和误触取消只追踪常规键盘组合键（左右修饰键、主键盘/小键盘、F1–F12、方向编辑键）及显式绑定的热键，忽略媒体/音量/浏览器/启动键（0xA6..=0xB7）、压 Alt 菜单的空键（0xFC/0xE8/0xFF）、输入法过程键（0x15..=0x1F/0xE5/0xE7）、通用无左右修饰键（0x10..=0x12）、OEM Fn 常用的 F13–F24 和截屏/Pause/锁键（2026-12-17 实测 `0xB1` 上一曲媒体键缺抬起且卡在 `GetAsyncKeyState` 导致山谷热键完全失灵，Typeless 仍正常触发）。诊断开着时每段录音的说话键事件写进 `logs/keys.log`（只有修饰键和说话事件，不记打出的字）。
- **屏幕取词**（2026-12-15 用 REA 拆过 Typeless 的 `ContextHelper.dll` 和主进程 JS 后重写，`win.rs screen_text` + `context.rs`）：
  - 读法照 Typeless：录音一开始在后台读前台窗口，不让录音等它。第一次碰某个窗口先「打招呼」（`WM_GETOBJECT` lParam=1 + `EVENT_SYSTEM_ALERT`），Chromium / Electron 才建完整无障碍树；读输入框光标前后各 1000 字、窗口标题、窗口里所有 Document 的可见范围（聊天软件的消息区和输入框是两个 Document），不够再一次 `FindAll` 取看得见的文字节点。上限约 10000 字，整体 2.5 秒截止；松键时还没读完最多再等 0.4 秒。密码框、非前台窗口不读。Typeless 对应参数：可见文字 10000 字 / 500 ms，光标前后 1000 / 1000 / 500 ms。
  - 原文只在内存里用，不写盘；历史 `meta_json` 只记 `screen_terms` 个数、`screen_chars`、`screen_ms` 和换了哪些词（`screen_fixes`）。诊断命令 `valley.exe --screen-probe <口述> [等几秒]` 只打印统计和抽到的词。
  - 用法：整理模式把屏幕文字放进 `<screen>` 给 DeepSeek（见下）。原来给本地整理用的「读音纠正」（`context::sound_fix`，鼠标红→鼠标宏）和屏幕提示随本地整理一起停用，代码只留给 `--screen-probe` 诊断。
  - 中文抽词按新词发现的边界判断：出现 2 次以上，且左右邻字各有 2 种以上（行首行尾、标点算不同），首尾不是 的了是在我你 这类虚字。同一句话重复显示时切出来的碎片（「型榜单前十已」）不算词。
- **录音期间持续读屏**（用户 2026-12-15 定，只在整理模式）：录音一开始读一遍，之后每遍读完隔 3 秒再读（一遍约 1.2～1.4 秒，单个后台线程，新录音顶掉旧的），松键或取消就停，最长 10 分钟。每遍和之前的合并：标题、光标前后取最新，录音中滚走的行留在前面、最新看得见的放最后，合并后最多 2 万字；整理仍只取 6000 字，不会越读越贵。历史 `meta_json.screen_reads` 记读了几遍。
- **屏幕文字按相关度挑**（用户 2026-12-15 定）：合并后的可见文字超出 6000 字时，不再只留最后一段（一段 2 分钟边说边往上滚的口述，合并 1.7 万字，说话时正看着的「40 块里截断了 36 块」「eval/distill_targets.py」「读屏」都被截掉了）。现在每行和口述共有的英文词、数字、相邻两字的模糊拼音（不计声调，zh/ch/sh≈z/c/s，后鼻音≈前鼻音，所以「毒品」对得上「读屏」）按稀有程度加权打分，分高的先放，剩下的给最靠下的行，再按原顺序拼回（`context.rs pick_lines`）。仍然 6000 字封顶，成本不变。
- **整理带屏幕文字**（用户 2026-12-15 定）：整理模式在录音开始时读屏幕，把窗口标题、光标前 800 字、光标后 300 字、窗口可见文字（超了留靠下的）拼成最多 6000 字放进 `<screen>`，系统提示加一条「只用来判断专名和同音错字，不复述、不加话」（当时 `DEEP_PROMPT_VER` = `deep-v3+cb+screen`）。像密码、密钥、链接的行不发。
  - **提示词 `deep-v6+cb+screen+py` 拼音耳朵精修**（2026-12-21 上线）：
    - 在 `deep-v5` 基础上为 `<input>` 自动附带无声调拼音序列 `<pinyin>`（`pinyin` crate，≤ 600 字封顶），并将采样温度降为 `0.0`；收紧四条铁律：① 借 `<pinyin>` 破除字形误导（`wu qian zi→5000 字`、`ke ku mi xin→刻骨铭心`、`wu xiao shi→5 小时`、`wang chi→网址`、`bu da...qian dao→补打...迁到`），严禁只按字形瞎凑假词（如 `无钱字→无签字`）；② 半句改口只删不编，严禁脑补未说出的宾语（禁改成 `也不靠血腥`）；③ 保留说话人真实情绪语气词（`他妈的`/`卧槽` 不和谐，短句 `为我` 不改 `帮我`）；④ `<terms>` 仍仅作候选参考，不盲套。7 条实机 Cohere 翻车句实测 7/7 全部修对。
    - `valley-text/src/dict.rs` 拉丁音近召回 `candidates_for` 加三道防误召回过滤：单个常见英文词探针跳过（双词组合探针如 `cloudcode`/`liquidclass` 保留）、原文已精确命中的词典标准词不再模糊拖出亲戚词（如 `OpenCode` 不再拖出 `OpenBot`/`OpenClaw`、`DeepSeek` 不再拖出 `DeepSWE`）、短词（≤5 字母）跨首读音骨架不匹配且收紧长度差比例（`len_diff > 4 || len_diff / len_max > 0.35`，修复 `eaglelight` 误召回 `Alight`、`cloud` 误召回 `Claude`）。
    - 数据目录 `vocab.json` 补录 13 条高频专名/误听别名与 3 组语境词组（Google 模型代号、本机硬件、杜比/转码），清理已删旧模式词；软删除 `learned.json` 中 13 条已引发或高危误杀的学词（备份在 `backup-vocab-cleanup-20261219`）。
  - 型号用 `deepseek-flash`（2026-12-15 从 deepseek-chat 换过来）：flash 默认先思考，不关会慢、贵、被截断（蒸馏时 40 块截断 36 块），山谷对官方端点一律带 `thinking: disabled`。关思考后 8 条实测：flash 和 chat 输出相似度 0.89～1.0，chat 自己跑两次 0.92～1.0，输出 token 几乎一样、没有思考 token，返回的 `model` 都是 deepseek-flash——chat 只是旧名字的映射。
  - A/B（`eval/deep_screen_ab.py`，今天 8 条真实口述，屏幕用 Claude 会话还原约 4800 字）：带屏幕后长口述明显更准（例如 decision点mdcloud.exe→decisions.md、claude.exe），短句和不带差不多；每次多约 2,100 token。
  - 成本：带 6000 字以内的屏幕文字约为不带的 5 倍，按日常用量每月约 9～11 元。
- **错音记忆停读并删除**（用户 2026-12-16 定）：后端不再读 `mistake-memory.json`，数据目录里的文件已备份后删除。整理时的 `<terms>` 仍带学词待确认建议（`learned.suggestions`）里在原文命中的「错→对」（`dict::candidates_for`）。
- 个人用词表同音提示（`eval/vocab_hints.py`，第①层）2026-12-15 在 bench_ls200 实测无净收益（cer_core 27.27→27.86，好 14 条坏 13 条），不上线。

## 用词数据与历史字段（阶段 4，2026-12-16；2026-12-21 移除移动端/跨设备同步）

- **个人用词只剩数据目录里的三份**（`%APPDATA%\local.valley.voice\`）：`dictionary-v2.json`（前端分拣出的词条和分拣决定）、`learned.json`（学到的词和待确认建议）、`vocab.json`（内置别名和中文语境词组，用户 2026-12-16 定放数据目录）。`vocab.json` 第一次启动正式版时按程序自带的 `app/src/data/seed-aliases.json` 写一份，之后以数据目录那份为准；加一条误听改它、重启山谷生效，不用重新编译。语境词组（原文出现任一 `triggers` 就把 `terms` 放进 `<terms>`）原来写死在 Rust 里，现在是它的 `context` 段。旧 `dict.json` 不再读（文件留着）。前端不再打包别名表，也不再把它拼进推给后端的词条。
- **保留的字段（2026-12-21 起不做跨设备同步，仅保留兼容与审计）**：
  - `config.json` 的 `owner_id`（所属人）、`device_id`（这台设备），第一次启动正式版时随机生成，前端改不了。
  - `learned.json` 每个学到的词有 `id`、`updated`（毫秒）、`deleted`、`owner`、`device`。
  - `dictionary-v2.json` 的 `decisions.stamps` 按词条编号记最后一次改决定的时间和来源，后端对比新旧决定自动记。词条列表本身是从 Typeless 词典原件和决定算出来的，不单独同步。
  - `history.sqlite3` 的 `entries` 加 `updated`、`owner`、`device` 三列（旧行 `updated` = 开始 + 时长）；编号照旧 `v-开始毫秒`。
- **删除留空白标记**（用户 2026-12-16 定）：删学到的词，条目留着但别名清空、标 `deleted`，匹配和词典页都不看它，再学到同一个词就复活、编号不变；删山谷历史记录，原行照旧删掉，`tombstones` 表只记编号、删除时间和来源，正文不留。Typeless 导入的记录不同步，删除照旧。
- 改结构前的备份在数据目录 `backup-stage4-20261216`。
- **数据目录是仓库 `data/` 的 Junction（2026-12-21 实盘核查）**：`%APPDATA%\local.valley.voice` → `<repo>\data\settings`，`%LOCALAPPDATA%\local.valley.voice` → `<repo>\data\local`。仓库根下的 `data/` 是现役数据（配置、词典、历史库、日志），不是过期缓存，**绝不能当残留删除**。
## Typeless 跟录（阶段 5，2026-12-16）

- **代码都在 `app/src-tauri/src/typeless/`**：共用说话键、拦它的粘贴、藏它的录音条（`bar.rs`）、只读导入它的历史和录音（`history.rs`）。别处只调这个模块。
- **总开关与协同方式**：设置 → 关于 → 「Typeless 协同」三档可选（`config.json` 的 `typeless_mode`：`off` 仅用山谷 / `shadow` 隐藏跟录 / `both` 同时显示，兼容旧布尔字段 `typeless`）。`off` 不共用说话键、不干预界面与粘贴、不自动同步历史（已导入记录留着）；`shadow` 隐藏 Typeless 录音条并拦其晚到粘贴；`both` 共用说话键但保留双方原生录音条与粘贴。个人版默认 `shadow`，公开新装默认 `off`。
- **山谷没出字时让 Typeless 兜底**：识别出错、没听到说话、录音太短这三个出口撤掉拦截（`typeless::allow_paste`），Typeless 那次结果照常上屏。按 × 取消、密码框照旧拦（无输入框/未就绪时山谷已自动复制文字，仍拦 Typeless 防重复上屏）。拦截仍在松键时挂上，不改成成功后才挂（Typeless 有时 1.5 秒就到）。
- **藏起它的录音条**：Typeless 的条画在一个标题为 `Status` 的透明窗口（`Chrome_WidgetWin_1`，进程 `Typeless.exe`）里，空闲时是左上角的小框，干活时撑成屏幕下方一大块，常盖住山谷的胶囊。山谷开始录音到拦粘贴的时限内，它一撑开就 `ShowWindowAsync(SW_HIDE)`，回到空闲小框或过了时限再还原；山谷启动时把上次没还原的还原。2026-12-16 用模拟说话键试过：藏起来以后它照常录完、照常写历史库，不会自己再显示。不改 Typeless 的文件和设置。
- **胶囊不变，左边加小球**（用户 2026-12-16 定：胶囊维持现状，不改长条）：藏着它的条、它在录或在整理时，胶囊左边画一个深色玻璃小球（中间一个跳动的点），右边留同宽空位，胶囊仍居中；只跟着山谷的胶囊出现，胶囊收起就没了。共用说话键时胶囊窗口宽 316（不共用 240）。
- **取消时让它也停**：点按模式下用说话键开始的录音，按 × 或 Esc 取消时，Typeless 那边还在录（Esc 被山谷吞了，× 它收不到），以前要等下次按说话键才停，两边从此一开一关。现在它的条撑开着就替用户按一下说话键让它停，它的结果被拦截吞掉。不发 Esc：前台程序也会收到（Claude Code 里是打断）。
- **Typeless 2.17 键盘助手抢钩子与吞键兼容**（2026-12-22 修订）：IDA 反编译 `KeyboardHelper.dll` 确认 Typeless 2.17.0 在独立子进程启动 `WH_KEYBOARD_LL` 前会创建隐藏消息窗口 `Typeless_simplylab_KeyboardHookMessageWindow`（`HWND_MESSAGE`），匹配目标热键后直接 `return 1` 吞掉凑齐热键的最后一个键（如 `LAlt`）及其抬起，导致两件事：① 山谷排在它后面时收不到 `LAlt↓/↑`；② 即使山谷排在链首，下游 Typeless 吞掉 `LAlt↓` 也会让 Windows 不更新 `GetAsyncKeyState(LAlt)`。现行实现（`win.rs`）：① 钩子线程提升至 `THREAD_PRIORITY_HIGHEST`（参考 `KeyboardHelper.dll`），并用线程自带 `WM_TIMER` 每秒 O(1) 检查 `Typeless_simplylab_KeyboardHookMessageWindow`（未来改名时退回检查 `Status` 窗口）句柄变化，仅在协同开启且 Typeless 启动/重启时按 100/600/1500 ms 错峰重装钩子压回链首，并严格避开按键按下/录键/拦粘贴期（删除 1 秒全进程快照线程与 8 秒周期性摘装，移除 `ToolHelp` 依赖）；② `handle_raw_input` 改按每键 `HOOK_SEEN_DOWN/UP_MS`（80 ms）判定主钩子是否漏掉该键，正常路径立即返回，既能对选择性吞键兜底自愈，又彻底消除早版删掉 `hook_silent` 返回后引发的 1 ms 误发 `TalkUp`、`Esc` 双触发、录键竞态和自有 `SendInput` 回环；③ `sync_stale_down` 对共用热键下被下游 Typeless 吞掉的凑齐键（`TALK_TRIGGER_VK`）不做 `GetAsyncKeyState == 0` 误驱逐，恢复按住说话与 `Ctrl+Alt+其他键` 误触取消。隐藏跟录、拦粘贴、藏条行为不变。

## 发版与运维门禁（2026-12-21）

- 一次性双窗记事本演示（`typeless/demo.rs`）已删除，回归纯隐藏跟录与粘贴拦截。
- 统一使用 `scripts/valley-ops.ps1`（`ship / audit-dict / brief / golden`）串行执行门禁、构建、三处 SHA-256 核对（`cargo-target`、`app/release/valley.exe`、桌面快捷方式）与存活进程校验；同步提供跨 CLI 全局 Skill `valley-ops`。
- 「同步 Typeless」后直接切到 Typeless 历史，可查找和复制本机记录。差异标签只表示两稿不同，不能判定哪一边正确。
- 新装预填 DeepSeek 官方端点和 deepseek-flash，缺 Key 时不为整理读屏和发请求。已有配置保留。

## 悬浮球

- 设置 → 听写 → 「晃动鼠标呼出悬浮球」，默认开（`config.shake_ball`）。快速左右或上下大幅晃动鼠标三个来回，球出现在当前屏幕正中央；点球开始录音，再点完成，右键取消。山谷正在处理上一段录音时不呼出。
- 球和快捷键的录音胶囊都能按住波形拖动。原输入框失去焦点时，结果改成结果条：左侧可拖动，点开看全文。
- 2026-12-16 按现有代码补记（之前没有条目）。

## 启动

- **开机自启动，默认开**（用户 2026-12-16 定：重启后山谷没起来）：正式版每次启动把自己（带引号的完整路径）写进 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `Valley` 项，登录后只在托盘启动、不弹窗口；设置 → 关于里可以关，关了就删这一项。调试版不写。

## 历史与花费

- 历史只存文字和诊断，不存音频；双录时播放直接读 Typeless 的录音。
- 每次整理记 DeepSeek 返回的 token（缓存命中 / 未命中 / 输出），按官网价估算花费写进 `meta_json.deep_usage`。价格表在 `polish.rs deepseek_offpeak_price`，2026-12-15 核对；改价时同步改 `Insights.tsx` 的 `PRICE_DATE`。
- 洞察页（听写 → 模式卡 → 洞察）只用本机历史库的真实数据：字数、时长、每分钟字数、活跃热力图、近 30 天趋势、DeepSeek 花费。不算“节省时间”（要假设打字速度，属于编造）。

## 组件库

- `app/src/components/liquid-glass/` 原样拷贝自 bilalgursen/liquid-glass，2026-12-10 逐文件核对无本地改动。原库提交号当时没记，下次升级时补上。
