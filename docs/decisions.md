# 山谷 Valley · 现行已定决定

只记现在生效的决定和定下它的日期。过时的整段删掉，不留历史（历史看 git）。界面和干活规矩在根目录 `AGENTS.md`。

## 目标

完全替代 Typeless：识别在本地（Cohere Transcribe 2.0），整理交给云端（DeepSeek）。本地大模型整理整套推翻（用户 2026-12-15 定）。

平台：Windows 桌面端为主；安卓端 2026-12-24 从头重做（用户当天改了 12-21「不做移动端」的决定，旧安卓版的设计不沿用）。以后可能适配 macOS（可考虑 Metal），现在不做。

## 安卓端（`android/`，2026-12-24）

- **悬浮球就一个圆**：点一下开始录音，再点一下结束并整理，拖动换位置。录音时球里是声音条，整理时球里写「整理中」，球不变大、不挪位。不做长条胶囊、不做按住说话。2026-12-25 修订：录音中（`LISTENING`）或整理中（`WORKING`）长按悬浮球 0.45 秒触发震动并立即取消本次口述（`BallView` 长按回调 + `BallService.cancel()`，递增会话号丢弃后台结果，不上屏也不写历史），外观仍只有一个圆球。
- **识别在手机本地跑 Cohere Transcribe 2.0，和桌面同一个模型文件**，不用 SenseVoice（用户定），也不用 Nano：最难的 15 条录音字错率，电脑 30.67%、手机 32.49%、Nano 39.23%。Find X9（天玑 9500）上 6.5 秒实测语音经混合 SME2 加速后热识别用 **1.05 秒**（6.2× 实时，原 i8mm 基线 1.91 秒，-44.8%），冷装载经 8 核 mmap 并行重排从 10.3 秒降至 **3.4 秒**（3× 提速）；2026-12-25 定为统一「智能随键盘驻留」：键盘弹出后台 8 核并行预热（实测 1.82s），键盘收起且空闲满 3 分钟、或锁屏 `ACTION_SCREEN_OFF` 闲置 30 秒自动 `unload()` 释放约 2.5 GB 匿名重排堆，让无障碍常驻进程回落 < 120 MB，从根源避开 ColorOS Athena `o-kill(4013)` 与 ZRAM 换页假死；不再提供「模型始终常驻内存」开关（用户 2026-12-25 指出全天常驻有风险却做成开关很奇怪，改为固定策略，设置页只静态显示「随键盘预热 · 闲置 3 分钟释放」）。每次 `Asr::transcribe` 入口按缓存的最高频 4 核列表微秒级重绑大核（修复退后台被内核 cpuset 洗到 `cpu0-3` 后永久锁小核），并直接显示本应用实时 PSS 内存占用与一键预热/释放，系统内存极紧时 `onTrimMemory` 自动让出。
- transcribe.cpp 打 `android/patches/transcribe-cpu-repack.patch` 并开启 Arm KleidiAI + Armv9.2 SME2（`-DGGML_CPU_KLEIDIAI=ON`，`-DGGML_CPU_ARM_ARCH=armv9.2-a+dotprod+i8mm+bf16+fp16+sve+sve2+sme+sme2`）：**混合分流重排**把编码器 578 个矩阵权重（`enc.*`，GEMM）送进 `CPU_KLEIDIAI` SME2、解码器 88 个权重（`dec.*`，M=1 GEMV）送进 `CPU_REPACK`（消除解码期共享 SMCU 争用），非 SME2 旧机检测到 KleidiAI 不支持 `Q4_K` 时整包自动回落 `CPU_REPACK`（避免非 SME `Q8_0` 乱码）；装载阶段直接从只读 mmap 池化多核并行重排（LPT 调度），装载后再将识别线程动态绑至最高频 4 颗大核（天玑 9500 为 `cpu4..7`），SME2 机型默认 `GGML_KLEIDIAI_SME=3`（不设 `GGML_TOTAL_THREADS` 以避开上游单槽打包缺陷）；停麦后立刻 `flushTail` 提交尾段与读屏收尾并行，DeepSeek 首次请求复用 Keep-Alive 连接池（遇瞬时断流仍建全新 `ureq::Agent` 重试）；移除无效伪 ADPF 封装 `PerfHint`。
- 文字规则、切段、拼接、整理和桌面共用 `valley-text`，不另写一份。手机每段改为 14/18/22 秒（2026-12-26；此前 28/34/40 在旧 100 条长录音上整理后 cer_core 37.45%、专名 90.40%）；14 秒起遇 460ms 停顿即切、18 秒放宽到 240ms 换气、22 秒硬切，配合持久大核线程池让 48.9 秒实测切成 4 段、停麦后尾段等待约 1.9 秒。说话时边录边识别。
- 2026-12-26 手机端识别提速（transcribe.cpp `android/patches/transcribe-threadpool.patch`）：模型级常驻 `ggml_threadpool`（4 线程，主线程 4-7、3 个工作线程各自 strict 绑到 4/5/6 大核，poll=50）一次创建、跨 graph 复用，不再每生成一个 token 新建/销毁 pthread，并在非 disposable 持久池下跳过 `clear_numa_thread_affinity`；会话 KV 显式 F16。Find X9 实测 48.9 秒长口述全程保持同一组 `valley-asr` TID，Cpus_allowed_list 全部落在 4-7（4/5/6 + 4-7）。`load_ms` 现在把排在 `Job::Load` 后面的 `Decode` 等装载耗时从 `asr_queue_ms` 拆回 `load_ms`。
- 2026-12-26 悬浮球两段式进度：停麦进入 WORKING 先显示「识别中」，本地尾段识别完成、即将调用 DeepSeek 前切到「整理中」；原话模式保持识别中直到出字打勾。外观仍是同一个圆球。
- 2026-12-26 手机本地模型双档（可选实验档）：满血 = Cohere Transcribe 2.0（默认，1.64 GB）；极速 = Fun-ASR-Nano-2512 Q6_K（690 MB，SHA-256 `bae6ca97…`，桌面 `scripts/models.json` 新增 `asr_fast`，手机设置「识别模型」用极速/满血切换，未下载时走系统下载和 SHA-256 校验）。实测：trap15 字错率 Cohere 30.67%、Qwen3-ASR-0.6B-Q6_K 无词表 30.96%、Qwen3-ASR-0.6B-Q6_K Top-30 词表+回声护栏 28.61%、Qwen3-ASR-0.6B-Q4_K_M 32.92%、Fun-ASR-Nano-Q6_K 26.54%；bench_ls200（14/18/22 切段 + 生产 DeepSeek）Fun-ASR-Nano 整理后 cer_core 28.10%、term_recall 73.14%、退回 0，对照现役 Cohere 基线 25.29% / 88.65 / 0（cer_core 差 +2.81pp、专名差 -15.51pp，均未达准入线）；Find X9 真机 PSS Fun 1.06 GB 对 Cohere 3.20 GB（-67%），但无重排加速时 Fun 约 3.8× 实时、Cohere 约 4.8× 实时（未达 1.8× 准入），因此极速档保留为可选实验档，默认仍满血，待用户决定是否设默认；Fun-ASR 与 Qwen3 的混合 KleidiAI/CPU_REPACK 重排在 droid 上会在 `ggml_backend_sched_split_graph` 崩溃，只在 Cohere 上启用混合重排。
- 2026-12-26 词表偏置与回声护栏（`valley-text::vocab_bias`，安卓 JNI 与桌面评测共用）：只对支持 `TRANSCRIBE_FEATURE_VOCABULARY` 的模型传入最多 30 个 `words.json` 启用专名（仅 canonical，英文技术词优先，按 updated 降序，跳过日常词）；若输出最后分句去掉标点空格语气词后完全由词表词拼接而成，则用空词表对同一音频重跑，干净结果不带这些词就采用无偏置结果。Cohere 不支持词表，自动不传。
- 写字走系统的无障碍输入通道，不抢焦点；整理模式下按设置开关在后台读取前台窗口可见文字与光标前后各 1000 字（2.5s / 1 万字上限，每 3s 重读，停下最多等 0.4s，复用 `valley-text::screen` 合并、敏感行过滤与按相关度选 6000 字），原话模式不读，密码框不读也不写（2026-12-24 实测 8 个目标应用：QQ 537 字、Chrome 网页 798 字、Gemini 134 字、小红书 107 字、DeepSeek 79 字、ChatGPT/Grok 64～66 字均可读，微信返回空节点不暴露内容，不做截图识字）；没有输入框或换了输入框时弹结果卡，不乱写。
- 手机整理风格与桌面一致：`com.openai.chatgpt`、`ai.x.grok`、`com.google.android.apps.bard` / `com.google.android.googlequicksearchbox`、`com.deepseek.chat`、`com.larus.doubaom`、`com.anthropic.claude`、`com.moonshot.kimichat`、`ai.perplexity.app.android`、`com.manus.im.app` 走指令风格（`agent`），微信 / QQ / Telegram / 钉钉 / 飞书 / Discord / WhatsApp / 小红书 / B 站走聊天风格（`chat`），其余走默认风格。
- 悬浮球默认只在键盘弹出时出现（用户定），开关在主界面。
- 模型首次打开自动下载（用户定），和桌面 `scripts/models.json` 同一个文件、同一个校验值；交给系统下载服务，默认只走 Wi-Fi，校验过才启用。
- 2026-12-26 局域网借力电脑显卡识别：复用现有 TCP 38471 + TLS 1.3 证书指纹固定直连通道，Hello 增加可选 `op`（空/sync 走原同步，probe 仅验证连接，asr 走单段识别，电脑同时接待最多 4 个连接）；配对校验通过后手机发请求头 JSON（rate/samples/live）+ N×2 字节 i16 小端 PCM，电脑端交给本机常驻 Decoder 共用已预热 CUDA 引擎（不触发桌面胶囊/剪贴板），回 `{ok,text,ms,gain_db,empty}`。手机仅在已配对 + 设置开关「同 Wi-Fi 借用电脑显卡识别」（默认开）+ 物理 Wi-Fi 下，点球开始录音时后台对首选 IP 做 180ms TLS 探活；在线则本次口述走 lan_pc 且不再额外预热本地模型（键盘弹出时的随键盘预热仍可能已装载），不在家/超时/单段失败立即原地回退本地同段 PCM（零丢字），历史 meta_json 记 `asr_backend`（lan_pc / local_sme2 / local_qwen3），设置运行状态弹层按后端显示「识别 x（电脑显卡协同 / 本机极速模型）」。Find X9 真机实测同 Wi-Fi 46.6 秒长口述走 lan_pc：尾段 wait 0.53s、停麦到上屏 1.63s；录音中途关掉电脑后在 ~180ms 连接超时内原地回退 local_sme2 成功出字。
- 支持单台手机扫码配对，手机与电脑仅走局域网自动直连（不再使用云同步）。界面用原生 View（交互使用 `androidx.recyclerview` / `androidx.viewpager2` / `androidx.dynamicanimation` 三个官方轻量 View 库，ZXing Core 仅负责本地解码二维码，不用 Compose 和 WebView）；深浅双主题对齐桌面 `styles.css`（「晨雾青谷 / 沉稳岩灰」，克制青玉绿，浅色 `#197E64` / 深色 `#338C73`，去荧光薄荷绿与暗绿底块）；底部导航采用原生 API 33+ `RenderNode` + `RenderEffect.createBlurEffect` 悬浮毛玻璃可拖动胶囊 `FloatingBlurDock`（仅 0.25× 裁剪降采样 54dp 投影区、按需刷新零静置开销、单遍绘制零重影、拖动动量弹簧落位）；接入 Android 13+ 预测性返回，字体跟随系统并强化 `tnum` 等宽数字与字重阶梯；历史页改 `RecyclerView` 后台预解析与紧凑单行元信息、词典页改 M3 Inset-Grouped 连续分组列表，仅停留在历史页时每 15 秒同步；电脑端历史页与洞察页同步补充「全部 / 电脑 / 手机」来源标注与筛选。
- 2026-12-24 真机优化。录音开头检查进程换出量，超过 64 MiB 时，在识别线程按 8 MiB 分块预读重排后的模型权重，最多 2 秒，停麦或取消时停止，内核不支持即跳过。悬浮球整理转圈单独做旋转动画。滑页时底栏只跟实际页偏移，点按和拖动时只走底栏弹簧。包名转为可读应用名。
- 2026-12-25 移动端 Alight 视觉定稿：22dp 主卡片、14dp 内嵌槽、28dp 抽屉顶角与全胶囊交互按钮；深浅主题使用微渐变、顶部高光与低饱和松青主按钮，图标统一为 Hugeicons 矢量路径。历史按日分组并显示当天条数；词典提供「词库 / 场景提示 / 已忽略 / 快捷短语」四个分区，待确认作为列表首项随滚动移动；洞察首卡采用主视觉微松青底，30 天零值日期绘制 3dp 微基准点；底栏收紧至 54dp，下方 88dp 三段渐隐遮罩覆盖系统手势条上方缝隙。
- 2026-12-25 无障碍保活与掉线提醒（`BallAlert.kt`）：真实存活态同时核对 `Settings.Secure`、`AccessibilityManager` 活跃列表与 `BallService.running`（区分 `RUNNING / FAULTED / DISABLED`，杜绝被杀后界面仍显示「已就绪」）；提供一键「后台无限制运行」电池白名单引导防 ColorOS `o-kill`；2026-12-25 修订：标准电池白名单已开后改为实际查询 `AppOpsManager.OPSTR_RUN_ANY_IN_BACKGROUND`（ColorOS「完全后台行为」对应 appop），已允许则显示绿色「完全无限制 ›」，未允许才给出「去应用详情 ›」（`ACTION_APPLICATION_DETAILS_SETTINGS`），不再拿 24 小时历史 o-kill 记录反复催用户；`onUnbind` 即时通知并配 15 分钟极轻巡检 `AccessibilityWatchJob` 捕捉静默强杀，恢复后自动消通知。
- 2026-12-26 移动端继续提纯（用户反馈小字太多）：主界面去掉非必要说明小字——设置页移除各开关副标题、模型驻留行与耗时小字（耗时改点「运行状态」看说明弹层）；洞察页 KPI 卡片保留标题、主数值与当天数据，热力图/柱状图按需显示选中日期和数值；历史页全部加载完不再显示尾部小字；词典主列表只留词条本身，别名收进点开后的编辑面板。
- 2026-12-26 无障碍掉线一键恢复：声明 `WRITE_SECURE_SETTINGS`，本机经 adb 一次性授权后，点设置页/横幅/试说提示里的恢复入口会直接写回 `enabled_accessibility_services` 并拉起 `BallService`（自动刷新为「运行中」）；未授权的新机自动回退到系统无障碍设置页。悬浮球改为缩放淡入淡出出现/消失、键盘顶起时 190ms 平滑位移，并先切 LISTENING 态再把 `AudioRecord` 初始化放到后台线程，第一次点球不再卡顿。
- 2026-12-25 移动端四页提纯：配置引导改为约 44dp 单行紧凑胶囊（只挂在「历史」与「设置」页，洞察/词典不挂）；词典页「待确认」移入列表滚动流、顶部分段摊平为「词库 / 场景提示 / 已忽略 / 快捷短语」；历史页默认「全部时间」按日流式列表、日期头显示真实当天总数；手机「收词」面板接入 `valley-text::learn::suggest_pairs` LCS 差异候选芯片，点一下自动填入；设置页「试说一句」在无障碍未运行时即时提示并可点击跳转。
- 2026-12-26（0.4.5）洞察恢复各来源的今日新增字数、录音时长、平均语速与听写次数。按钮用深青玉绿配白字，深色状态文字用柔和浅青。
- 2026-12-26（0.4.6）历史按天分组，每条独立卡片间隔 10dp。卡片直接翻译、切回原文和复制当前文本，长按翻译或点目标语言切换语种，译文仅临时显示。点正文在独立面板查看全文、原话、收词和删除，关闭不滚动历史列表。日期选择器以圆点标出有记录的日期，选中后显示条数，支持与来源和搜索条件组合。
- 词条、场景和历史收词共用顶部固定的取消、保存操作，输入框最小 50dp；别名和场景标签可点击编辑，保存包含未按加号的草稿，有改动时退出须确认。
- 构建：`scripts/build-android.ps1 -Install`。

## 识别与整理

| 项 | 决定 | 日期 |
| --- | --- | --- |
| 两种模式 | 只留「忠实听写」（本地识别 + 词典替换，不联网）和「整理」（`mode = "deep"`，DeepSeek 整段整理，默认）。本地 Qwen + LoRA 整理、选区改写、停顿试算、`restore_terms` 全删，`runtime/polish`、`runtime/llama.cpp` 一并删除。旧配置里别的模式读的时候一律当「整理」。没配 API 或调用失败时用识别原文，胶囊提示原因。 | 2026-12-15 |
| ASR | 桌面使用 Cohere Transcribe 2.0（Q8_0 / FFN Q4_K，依次尝试 CUDA、Vulkan、CPU）。优先考虑单次听写延迟与技术词识别。比较模型时对齐录音、处理阶段和标点规则，分开报告整段识别耗时与松键到交付耗时。 | 2026-12-21 |
| 词典提示进识别 | 仅支持词表的模型通过 vocab_bias 接收最多 30 个启用专名，保留回声护栏。专名用本地词典替换，整理模式额外提供 `<terms>`。 | 2026-12-21 |
| 长口述切段 | 切段时往前带 1.2 s（60 帧）重叠，拼接时用文本重叠去重（`text::drop_overlap`），防止切口处吞音节。2026-12-25 区分「引擎健康返回空输出」与「引擎真报错」：停麦尾段/整段短录音两遍都空串一律 `Ok(None)` 继续整理交付；中途实时切段空串但波形疑似有轻声仍标 `Deferred` 留到尾段重试；桌面尾段真报错且已有前段文字时先写剪贴板、更新 `last` 并保存带 `meta_json.tail_error` 的历史，绝不丢稿。 | 2026-12-25 |
| 整理的防护 | 云端整理保留灾难熔断护栏 `guard::check_deep`（空输出/极端截断/短中句严重截断、短句扩写清单/失控膨胀、越界助手回复、内部标签泄漏、严重复读循环），2026-12-21 已彻底删除废弃的本地 4B 字面审讯严格护栏 `check` / `check_with_terms` 与 `--guard` 入口，2026-12-22 补齐短中句截断（16~59 字）与短句扩写列表拦截；熔断退回且原文连续 ≥ 36 字无标点时通过 `project_punctuation` 零幻觉投影断句标点保底；2026-12-25 改为 SSE 流式（`stream: true` + `include_usage: true`，兼容普通 JSON 响应）并细分阶段超时：首次请求建连 2 s、响应头 2.8 s、帧间读 2.8 s、首字 3.5 s（防高峰 `: keep-alive` 空等与 600+ 字长口述假死白等 11～28 s），遇断流/半截 EOF/阶段超时等 150 ms 后建全新独立 `ureq::Agent` 自动重试 1 次（4xx 不重试），并将重试次数与首次失败原因记入 `polish_chunks`。 | 2026-12-25 |
| 整理用哪家 | **只用 DeepSeek**（`deepseek-flash`，关思考），不做别家适配、不加别家兜底。2026-12-17 用真实提示词（系统提示 + 3 组示例，短句 / 长句带 6000 字屏幕）实测：Qwen 3.8 Flash、豆包 Seed 2.1 lite、GLM-5.3-Flash 每月都在 7～9 元（DeepSeek 约 8.6 元），成品差不多，DeepSeek 短句最快（0.64 s，缓存命中 0.02 元最便宜）；豆包 2.2 turbo 约 3 倍价、GLM-5-Turbo 约 5 倍价；豆包不关思考长句要 23～34 s。外部调研说的「便宜 6～13 倍」是拿旧版 qwen-flash 比的，不成立。 | 2026-12-17 |
| 显存 | 8 GB 上只常驻识别模型（满血约 1.7 GB），不再放润色模型。 | 2026-12-15 |

## 录音、重试和快捷短语（2026-12-26，方向 C）

- 两端正常结束保留 200 ms，取消直接停麦。均不压低媒体音量。桌面与手机都在约 2.2 秒持续无声时提示检查麦克风。
- 识别失败可重试。只留一个内存槽，16 kHz 最多 120 秒，三分钟过期。新录音、关闭和成功后释放，不写入历史音频。电脑保留未提交尾段和已识别前文，手机保留整次音频。重试仍检查输入目标。管理员窗口走剪贴板，普通输入框仅在粘贴后剪贴板未变时恢复原文字或不超过 32 MiB 的图片。
- 快捷短语在 words.json 的 snippets 中，独立按 id 和版本戳直连同步，删除保留墓碑。只匹配整次口述，忽略大小写、首尾空白、句号和问号，使用共享去口癖规则。命中直接交付原样正文，不进别名匹配、候选召回或云端整理。正文仍按听写历史设置保存。
- 高风险普通词别名在手动保存、确认建议时改为语境提示。少于 48 字的整理重试等待响应头最多 3.5 秒，首段内容最多 4.5 秒。安卓历史记录 polish_chunks。
- 桌面运行库包含 VC143 三个 DLL。ship 检查 PE 普通及延迟导入，并串行执行手机核心和 Release JVM 测试。

## 评测

2026-12-26 尾音模拟（eval/tail_probe.py cuda）。取黄金集 8 条不超过 15 秒的短录音，以最后一个高于 −44 dBFS 的 10 ms 帧为终点，提前 160 ms 模拟松手，末段振幅乘 0.32。全长轻声版末字与原参考一致的 6 条用于统计截断新增错误。另 2 条全长已经不一致。下表延迟为保留时间加桌面推理耗时的中位数，不包含手机 HAL、整理、上屏或人工听辨。双端共用这次模拟的最短零新增错误档，仍需真机复核。

| 保留 ms | 适用端 | 新增末字错误 / 6 | 与原参考末字不同 / 8 | 到识别完成 ms | 较 0 ms 配对增量 |
| --- | --- | --- | --- | --- | --- |
| 0 | 手机 | 5 | 7 | 276 | 0 |
| 70 | 桌面 | 5 | 6 | 345 | 73 |
| 120 | 手机 | 2 | 3 | 384 | 120 |
| 140 | 桌面 | 1 | 2 | 402 | 141 |
| 200 | 双端 | 0 | 2 | 473 | 209 |

- 集合：`bench_ls200`（200 条，长短各 100），语料在 `eval/corpus/`（不进 git）。参考稿是整理稿，不是逐字稿，所以绝对值偏高，只适合比相对好坏。
- 指标：`cer_core`（两边去口癖、去标点、数字归一后的字错率）、`term_recall`（参考稿里词典词和 3 字母以上英文词的命中率），与旧的 sim/cov 并列输出。`python -I eval/local_loop.py score` 只读已有 JSONL 重新打分；`asr-bench`（`--model` 换识别模型）走正式版代码（Rust `golden_replay`），`polish-bench` 走 `valley.exe --pipeline` 跑云端整理并记严格护栏原因。2026-12-16 起评测不再在 Python 里仿写切段、规范化、词典和护栏；`cer_core` 的归一是指标的一部分，冻结不追生产。
- 2026-12-15 基线（满血）：识别原文 cer_core 28.06 / term_recall 81.00；接 DeepSeek 整理 27.92 / 86.68，退回 7。

## 学词与收词（2026-12-23 修订）

- **手动改词自动学词 + 原位撤销（2026-12-23 恢复并加固；2026-12-24 阶段五双端共用）**：将差分提取、防脏词护栏与稳定等待纯逻辑下沉至共享包 `valley-text::learn`，桌面端与安卓端严格共用同一套规则。桌面端后台监听 UIA，安卓端在 `BallService` 自定义 `AccessibilityService.InputMethod` 监听 `onUpdateSelection` 并通过 `getSurroundingText` 读回（拼音组字 `candidatesStart/End` 期间不判断，停下 0.9 秒后再判，最多观察 60 秒，换输入框/清空/新录音立即停止，文字只在内存用完即丢）。拦截纯中文停用词/语气词/单字/纯数字、中文序数词与数词/数量短语（第一、第二、第1、第一年、两个等直接不学）、禁止 ≥ 4 字中文自动映射为单个普通英文词（直接丢弃不进退待确认）、纯中文长度差 ≥ 2 的改意思直接丢弃、拦截 2～3 位大写/字母数字代号（FID/PTH/D1/M5/V3）在 wrong 或 right 任一侧时绝不自动硬替换；明确纠错立刻入 `words.json` 并触发局域网直连同步，同时在桌面胶囊 / 手机悬浮球旁弹出 `「已将 X 改为 Y」` + 一键 **`撤销`** 按钮；拿不准的进词典「待确认」。
- **人工确认收词闭环**：在「历史」页双录对照卡右上角点「收词」，通过 Alight `ModalDialog` 弹出基于 LCS 锚点对齐的短差异片段供点击填入（过滤虚词/单字/整句改写噪音，避免 `这个 → 的` 误推荐），2026-12-25 起手机「收词」面板同样调用 `valley-text::learn::suggest_pairs` 显示 LCS 差异候选芯片（1~16 字非标点），点一下自动填好；确认后调 `accept_suggestion` 入词典并支持撤销；「词典」页将 `learned.json` / `vocab.json` / Typeless 导入三源在界面上统一呈现为单一「我的词库」（不向用户暴露底层来源标签，全部条目统一支持行内编辑别名与删除），有待确认词条时自动挂在顶部，右上角「添加词条」统一走单目标 `ModalDialog`。
- **松键锁目标交付与剪贴板如实反馈**（2026-12-22 修订）：允许录音中途切窗口，在松键那一刻快照 `release_target`；识别与 DeepSeek 整理结束后再次核对前台窗口，若松键后已切换窗口则拒绝错窗自动粘贴，改为复制并弹提示（≤ 40 字 Toast、> 40 字结果卡）；所有剪贴板复制分支必须校验结果，失败必弹结果卡如实报错，绝不假提示「已复制」。密码框照旧拦截。
- **历史 `pairs` 视图 B-Tree 范围索引**（2026-12-21 定）：`schema.sql` 为 `entries b` 增加 `b.started` 范围谓词（`PAIRS_VERSION = 4`），实库 588 对配对耗时从 45.3 秒降至 9.4 ms，结果集 100% 逐对等价。
- **Typeless 在后台跟录**（用户 2026-12-15 定：攒双录历史，以后模型改进有对照依据）：开着「保存听写历史」且本机装了 Typeless 时，两边共用说话键（山谷不注册 RegisterHotKey、钩子不吞说话键，鼠标宏一按两边都录）。Typeless 松键后约 7 秒才出结果（山谷约 2 秒），从山谷松键或取消起 30 秒 + 录音时长 1/10 内吞掉别的程序注入的 Ctrl+V（山谷没出字时放行，见「Typeless 跟录」），吞到一次后只再留 0.8 秒（`typeless::recording_ended`），否则你已经发送它又贴一遍。真人按的 Ctrl+V 和山谷自己的不受影响。不做老师换字。本机 Typeless 历史只读同步到历史页 / 洞察页（`sync_typeless`），不调它的私有接口。
- 键盘钩子照常认别的程序模拟的说话键（用户靠鼠标宏模拟 Ctrl+Alt 触发，2026-12-15 一度忽略模拟按键导致鼠标只能触发 Typeless，已撤回）；按下状态位图（`DOWN` / `RAW_DOWN`）和误触取消只追踪常规键盘组合键（左右修饰键、主键盘/小键盘、F1–F12、方向编辑键）及显式绑定的热键，忽略媒体/音量/浏览器/启动键（0xA6..=0xB7）、压 Alt 菜单的空键（0xFC/0xE8/0xFF）、输入法过程键（0x15..=0x1F/0xE5/0xE7）、通用无左右修饰键（0x10..=0x12）、OEM Fn 常用的 F13–F24 和截屏/Pause/锁键（2026-12-17 实测 `0xB1` 上一曲媒体键缺抬起且卡在 `GetAsyncKeyState` 导致山谷热键完全失灵，Typeless 仍正常触发）。诊断开着时每段录音的说话键事件写进 `logs/keys.log`（只有修饰键和说话事件，不记打出的字）。
- **屏幕取词**（2026-12-15 用 REA 拆过 Typeless 的 `ContextHelper.dll` 和主进程 JS 后重写，`win.rs screen_text` + `context.rs`）：
  - 读法照 Typeless：录音一开始在后台读前台窗口，不让录音等它。第一次碰某个窗口先「打招呼」（`WM_GETOBJECT` lParam=1 + `EVENT_SYSTEM_ALERT`），Chromium / Electron 才建完整无障碍树；读输入框光标前后各 1000 字、窗口标题、窗口里所有 Document 的可见范围（聊天软件的消息区和输入框是两个 Document），不够再一次 `FindAll` 取看得见的文字节点。上限约 10000 字，整体 2.5 秒截止；松键时还没读完最多再等 0.4 秒。密码框、非前台窗口不读。Typeless 对应参数：可见文字 10000 字 / 500 ms，光标前后 1000 / 1000 / 500 ms。
  - 屏幕文字仅在内存中合并。整理时用 deep_text 截取相关行。历史仅记录读屏字数、耗时和次数，--screen-probe 仅输出诊断统计，不再提取短语或做同音替换。
  - 中文抽词按新词发现的边界判断：出现 2 次以上，且左右邻字各有 2 种以上（行首行尾、标点算不同），首尾不是 的了是在我你 这类虚字。同一句话重复显示时切出来的碎片（「型榜单前十已」）不算词。
- **录音期间持续读屏**（用户 2026-12-15 定，只在整理模式）：录音一开始读一遍，之后每遍读完隔 3 秒再读（一遍约 1.2～1.4 秒，单个后台线程，新录音顶掉旧的），松键或取消就停，最长 10 分钟。每遍和之前的合并：标题、光标前后取最新，录音中滚走的行留在前面、最新看得见的放最后，合并后最多 2 万字；整理仍只取 6000 字，不会越读越贵。历史 `meta_json.screen_reads` 记读了几遍。
- **屏幕文字按相关度挑**（用户 2026-12-15 定）：合并后的可见文字超出 6000 字时，不再只留最后一段（一段 2 分钟边说边往上滚的口述，合并 1.7 万字，说话时正看着的「40 块里截断了 36 块」「eval/distill_targets.py」「读屏」都被截掉了）。现在每行和口述共有的英文词、数字、相邻两字的模糊拼音（不计声调，zh/ch/sh≈z/c/s，后鼻音≈前鼻音，所以「毒品」对得上「读屏」）按稀有程度加权打分，分高的先放，剩下的给最靠下的行，再按原顺序拼回（`context.rs pick_lines`）。仍然 6000 字封顶，成本不变。
- **整理带屏幕文字**（用户 2026-12-15 定）：整理模式在录音开始时读屏幕，把窗口标题、光标前 800 字、光标后 300 字、窗口可见文字（超了留靠下的）拼成最多 6000 字放进 `<screen>`，系统提示加一条「只用来判断专名和同音错字，不复述、不加话」（当时 `DEEP_PROMPT_VER` = `deep-v3+cb+screen`）。像密码、密钥、链接的行不发。
  - **提示词 `deep-v7+cb+screen+py` 短句保意与本地层拆分**（2026-12-22 上线）：
    - 本地规则拆分为 `text::normalize`（输入前）与 `text::normalize_punct`（云端整理返回后只规范中英标点，不再二次删口癖/去口吃）；`drop_fillers` 不再删句中实义「嗯」与孤立应答「嗯？」；`drop_stutter` 单字仅折叠 3 连字或句首 2 连字，彻底消除「现在在家→现在家」「放在在线文档里→放在线文档里」误删。
    - `COMMON_EN_WORDS` 补齐 `linux`/`typescript`/`python`/`rust`/`docker`/`windows`/`android` 等常见技术词（消除 `Linux→Linuxdo` 误召回）；将 `深度认证`/`深度认识`/`Tablets`/`忽然退回` 等合法常用词从硬别名降级为语境候选，并软删除 `learned.json` 中 `精神→轻声`、`Whisper→Whispr`、`Zephyr→ZeppBridge`（备份在 `backup-rethink-20261222`）。
    - 极短纯中文应答（去掉标点 ≤ 2 字且无词典候选，如「嗯？」「好的」「收到」）直通不发云端；提示词升级至 `deep-v7+cb+screen+py`（新增短句保意铁律与第 4 组短句/成语 few-shot，锁定「认真的点」不改「认真地看」、「聚集进化/聚集造破→取其精华去其糟粕」、「山谷管理→山谷Valley」）。配套 16 条短句回归集 `eval/short_regression.py`。
  - **提示词 `deep-v8+cb+screen+py` 与确定性中英空格**（2026-12-25）：`valley-text::text::normalize_spacing` 在 Rust 确定性补齐汉字与 ASCII 字母/数字之间的单个半角空格（含 `%`/`‰`/`°C` 紧邻汉字；全角标点旁与 ASCII 内部不动，含 `/` 或 `\` 的路径/URL token 整段跳过），`normalize` 与 `normalize_punct` 双端生效；`DEEP_SYSTEM` 在不改 4 组 few-shot（保持 Prefix Cache 命中）前提下补入纯英文/双语分流边界、改口 vs 否定/对比/备选方案防误删边界、数字/序数/概数虚指与拆读缩写（`L L M → LLM`）细则。
  - **长口述不单独加规则，和短句用同一份 `deep-v8+cb+screen+py`**（2026-12-23）：试过两版「合并重复 + 分点」的长句规则，都没有明显赢过 v7，当天撤掉。盲选：v8 对 v7 是 4 比 5，v9 对 v7 是 6 比 4、平 2。v8 的「听不懂的片段照抄」压住了纠错（157 段里听错的词改对数从 159 掉到 139）；v9 纠错追平、口头词更少，但会漏掉个别具体内容。没有新的模型或新的信息来源，不再靠改提示词去追长句排版。
    - 对照工具 `eval/long_ab.py`：改整理提示词前后必须看 `report` 的「听错的词改对」，再用 `blind` 让用户选。口头词和分点数不能当成质量。
  - **结尾幻听不做音量门控**（2026-12-23）：718 段真实录音里，结尾静音段是 -50～-58 dBFS 的环境声，和轻声说话分不开；能切掉幻听的门槛会同时切掉几十段真话。也不另做语义删除。
  - 型号用 `deepseek-flash`（2026-12-15 从 deepseek-chat 换过来）：flash 默认先思考，不关会慢、贵、被截断（蒸馏时 40 块截断 36 块），山谷对官方端点一律带 `thinking: disabled`。关思考后 8 条实测：flash 和 chat 输出相似度 0.89～1.0，chat 自己跑两次 0.92～1.0，输出 token 几乎一样、没有思考 token，返回的 `model` 都是 deepseek-flash——chat 只是旧名字的映射。
  - A/B（`eval/deep_screen_ab.py`，今天 8 条真实口述，屏幕用 Claude 会话还原约 4800 字）：带屏幕后长口述明显更准（例如 decision点mdcloud.exe→decisions.md、claude.exe），短句和不带差不多；每次多约 2,100 token。
  - 成本：带 6000 字以内的屏幕文字约为不带的 5 倍，按日常用量每月约 9～11 元。
- **错音记忆停读并删除**（用户 2026-12-16 定）：后端不再读 `mistake-memory.json`，数据目录里的文件已备份后删除。整理时的 `<terms>` 仍带学词待确认建议（`learned.suggestions`）里在原文命中的「错→对」（`dict::candidates_for`）。
- 个人用词表同音提示（`eval/vocab_hints.py`，第①层）2026-12-15 在 bench_ls200 实测无净收益（cer_core 27.27→27.86，好 14 条坏 13 条），不上线。

## 用词数据与历史字段（阶段二 2026-12-24 统一为 `valley-store` + `words.json`）

- **跨端共用数据层 `app/src-tauri/valley-store/`**：不依赖 Tauri、Windows API 或全局单例，数据目录、所属人与设备编号由调用方传入；桌面端与安卓端共用同一套 `history.sqlite3` 与 `words.json` 读写、洞察统计和同步引擎。桌面端独有的 Typeless 导入、双录配对与耗时对比留在 `app/src-tauri/src/`。
- **历史库来源隔离**：桌面端写入 `source = 'valley'`（编号 `v-开始毫秒`），手机端写入 `source = 'phone'`（编号 `p-开始毫秒`），避免手机记录混入桌面双录 `pairs` 视图。历史列表、删除与洞察包含 `phone`，双录对照、耗时对比与诊断摘要仅统计 `valley`。删除山谷记录时在 `tombstones` 留空白标记并在同一事务登记 `sync_outbox`，两台设备同步删除。
- **个人用词合成单一文件 `words.json`**（改掉 2026-12-23「三文件原格式不变」的旧决定）：统一收编词条（`id = norm_key(canonical)`、`canonical`、`aliases`、`state` = 启用/待确认/忽略、`updated`、`deleted`、`device`）、语境提示组与待确认建议。改名等于删旧加新；删除词条真正留墓碑并移出匹配器（修复旧版导入词删不掉的问题）。首次启动时从旧三文件（`dictionary-v2.json`、`learned.json`、`vocab.json`）自动转换，旧文件原样留作备份不删除（2026-12-24 已在本机 942 条历史原文上验证转换前后替换 0 差异、语义召回 0 差异，18/18 黄金回放通过）。前端废弃的 `triage.ts` 与 `dictSync.ts` 已删除。
- **保留的备份与目录属性**：2026-12-24 迁移前已在线备份至 `%APPDATA%\local.valley.voice\backup-sync-20261224`。数据目录是仓库 `data/` 的 Junction：`%APPDATA%\local.valley.voice` → `<repo>\data\settings`，`%LOCALAPPDATA%\local.valley.voice` → `<repo>\data\local`，属于现役数据，**绝不能当残留删除**。

2026-12-26 删除仓库内旧 sync/，线上资源保持原状。

## 手机局域网直连（2026-12-25 取消云同步，改为纯局域网自动直连）

- **单次扫码配对与加密通道**：电脑版「设置 → 系统与关于 → 手机直连」显示一次性二维码（3 分钟有效），手机扫码或从图片读取并确认后替换旧配对。二维码含电脑私网 IPv4、TLS 1.3 证书 SHA-256 指纹与一次性票据。直连仅接受同网段私网来源，走 TCP 38471 + TLS 1.3，严格校验证书指纹后再发送配对凭据与业务数据（假冒电脑在握手阶段即拒绝）。电脑凭据由 Windows DPAPI 保护（持久化上次直连时间），手机凭据由 `AndroidKeyStore` 加密。任何一端解除配对均保留两端全部本地数据；电脑撤销配对后向旧手机显式返回 `unpaired` 停止重试。
- **匿名局域网发现与自动跟 IP**：手机连接时优先尝试已记住的电脑 IP；不可达时在物理 Wi-Fi 上通过匿名发现寻找新地址——主通道为 `wifi.bindSocket` 绑定的 UDP 38471 子网定向广播（绕过 VPN），辅通道为 API 33+ `NsdManager` 绑定同一 Wi-Fi `Network` 发现 `_valley._tcp.local.`（UDP 5353）。两端广播与探测仅携带由证书指纹派生的 16 字节匿名标签（`v-<16hex>` / `<16hex>.local.`），绝不包含设备名、用户名或任何文本内容；发现仅用于定位地址，身份仍完全依赖 TLS 1.3 证书指纹与配对凭据，连上后自动记住新 IP。
- **常驻自动补传与低功耗退避**：已配对时由常驻无障碍服务 `BallService` 监听物理 Wi-Fi（`TRANSPORT_WIFI` + `NOT_VPN`，不要求能上外网，开 VPN 也能收到），接入或获得 IPv4 后延迟 1.5 秒去重触发同步，服务重启和配对变更自动恢复/注销监听。在家说完一段、改词或删除后 2 秒内自动双向同步；出门离线时本地照常保存并记录 `sync_outbox` 待传数量，设置页平和显示「等待回到家里的网络」、上次同步时间与待传条数，不当错误、不清空上次同步时间。若手机先到家而电脑后开机，在 Wi-Fi 下短暂挂接低功耗 `NsdManager`（全程复用进程级常驻 `nsdExecutor` 且永不 `shutdownNow`，避免异步停服回调在 `ConnectivityThread` 抛 `RejectedExecutionException` 闪退）捕捉电脑上线通告并配指数退避（15s→30s→1m→2m→5m），同步成功或离开 Wi-Fi 立即停止。
- **数据一致与防丢防重**：每次直连先交换全量 `(tbl, id) -> (updated, device)` 版本清单，按 LWW（`updated` 晚的赢，同毫秒比 `device` 字典序）双向补齐山谷历史（`valley` / `phone`）、删除墓碑与 `words.json`（`word` / `context` / `suggestion`），不同步 Typeless 历史、录音、API Key、模型与设置。`offer_with_ack` 快照本轮覆盖条目，仅在 `finish_with_ack` 收到电脑回复并落盘后于同一事务清理 `updated <= sent_updated` 的待传记录，中断重试或在途新改动均不丢不重、不复活已删内容。
- **停用云同步与权限说明**：两端已彻底移除云同步界面、令牌、自动触发、额度重试任务与 HTTP 请求代码，不再访问 `valley.lingcang.page`（Cloudflare Worker `valley-sync`、D1 数据库 `valley` 与域名暂保留不动，待直连稳定后再单独决定）。安卓保持 `targetSdk = 36`，暂不在清单声明 `ACCESS_LOCAL_NETWORK`（避免 Android 17 上 `REVOKE_WHEN_REQUESTED` 触发回撤，沿用系统兼容授予；未来升 `targetSdk = 37` 时统一补运行时授权）。
## Typeless 跟录（阶段 5，2026-12-16）

- **代码都在 `app/src-tauri/src/typeless/`**：共用说话键、拦它的粘贴、藏它的录音条（`bar.rs`）、只读导入它的历史和录音（`history.rs`）。别处只调这个模块。
- **总开关与协同方式**：设置 → 系统与关于 → 「Typeless 协同」三档可选（`config.json` 的 `typeless_mode`：`off` 仅用山谷 / `shadow` 隐藏跟录 / `both` 同时显示，兼容旧布尔字段 `typeless`）。`off` 不共用说话键、不干预界面与粘贴、不自动同步历史（已导入记录留着）；`shadow` 隐藏 Typeless 录音条并拦其晚到粘贴；`both` 共用说话键但保留双方原生录音条与粘贴。个人版默认 `shadow`，公开新装默认 `off`。
- **山谷没出字时让 Typeless 兜底**：识别出错、没听到说话、录音太短这三个出口撤掉拦截（`typeless::allow_paste`），Typeless 那次结果照常上屏。按 × 取消、密码框照旧拦（无输入框/未就绪时山谷已自动复制文字，仍拦 Typeless 防重复上屏）。拦截仍在松键时挂上，不改成成功后才挂（Typeless 有时 1.5 秒就到）。
- **会话级跟录同步与 WASAPI 录麦状态监测**（2026-12-22 重做）：
  - 删除固定 `30s + 录音/10` 超时强行放回窗口的逻辑，改为 `typeless::bar` 状态机 + WASAPI `IAudioSessionManager2` 实查 `Typeless.exe` 是否持有活跃麦克风捕获会话，精准区分「正在录麦」与「正在云端整理」：
    - 悬浮球独立录音（`from_ball`）不进 Typeless 协同；共享模式下 `open/stop` 不再发 `0xE8` 消除按键期竞态；组合热键要求来源一致（禁止物理键与外部注入键混拼），并屏蔽 Typeless 粘贴自带的 `LCtrl(0x4C45)`，根治误唤山谷与盲按反开；
    - 粘贴拦截按会话计数（最多 2 槽支持连录重叠），优先精准识别 Typeless 注入签名 `dwExtraInfo` 低 16 位 `0x4C45`（全量 385/385 次实测一致），不误伤其他自动化工具；`allow_paste_for(session_id)` 只放行当前失败会话；吞到粘贴且窗口归零后立即释放隐藏；
    - 结束录音（含点 `✓`、`×`、`Esc`、按说话键漏停或连录相位反转）后，仅在 WASAPI 确认 Typeless 仍在录麦且键盘空闲时才补按至多一次停止键；若补按后 1.5 秒仍握麦（或 WASAPI 不可用超时），立刻撤回隐藏让用户一眼看见，绝不后台偷录。
- **Typeless 2.17 键盘助手抢钩子与吞键兼容**（2026-12-22 修订）：IDA 反编译 `KeyboardHelper.dll` 确认 Typeless 2.17.0 在独立子进程启动 `WH_KEYBOARD_LL` 前会创建隐藏消息窗口 `Typeless_simplylab_KeyboardHookMessageWindow`（`HWND_MESSAGE`），匹配目标热键后直接 `return 1` 吞掉凑齐热键的最后一个键（如 `LAlt`）及其抬起，导致两件事：① 山谷排在它后面时收不到 `LAlt↓/↑`；② 即使山谷排在链首，下游 Typeless 吞掉 `LAlt↓` 也会让 Windows 不更新 `GetAsyncKeyState(LAlt)`。现行实现（`win.rs`）：① 钩子线程提升至 `THREAD_PRIORITY_HIGHEST`（参考 `KeyboardHelper.dll`），并用线程自带 `WM_TIMER` 每秒 O(1) 检查 `Typeless_simplylab_KeyboardHookMessageWindow`（未来改名时退回检查 `Status` 窗口）句柄变化，仅在协同开启且 Typeless 启动/重启时按 100/600/1500 ms 错峰重装钩子压回链首，并严格避开按键按下/录键/拦粘贴期（删除 1 秒全进程快照线程与 8 秒周期性摘装，移除 `ToolHelp` 依赖）；② `handle_raw_input` 改按每键 `HOOK_SEEN_DOWN/UP_MS`（80 ms）判定主钩子是否漏掉该键，正常路径立即返回，既能对选择性吞键兜底自愈，又彻底消除早版删掉 `hook_silent` 返回后引发的 1 ms 误发 `TalkUp`、`Esc` 双触发、录键竞态和自有 `SendInput` 回环；③ `sync_stale_down` 对共用热键下被下游 Typeless 吞掉的凑齐键（`TALK_TRIGGER_VK`）不做 `GetAsyncKeyState == 0` 误驱逐，恢复按住说话与 `Ctrl+Alt+其他键` 误触取消。隐藏跟录、拦粘贴、藏条行为不变。

## 发版与运维门禁（2026-12-21）

- 一次性双窗记事本演示（`typeless/demo.rs`）已删除，回归纯隐藏跟录与粘贴拦截。
- 统一使用 `scripts/valley-ops.ps1`（`ship / audit-dict / brief / golden`）串行执行门禁、构建、三处 SHA-256 核对（`cargo-target`、`app/release/valley.exe`、桌面快捷方式）与存活进程校验；同步提供跨 CLI 全局 Skill `valley-ops`。
- 「同步 Typeless」后直接切到 Typeless 历史，可查找和复制本机记录。差异标签只表示两稿不同，不能判定哪一边正确。
- 新装预填 DeepSeek 官方端点和 deepseek-flash，缺 Key 时不为整理读屏和发请求。已有配置保留。

## 悬浮球

- 设置 → 快捷键与悬浮球 → 「晃动鼠标呼出悬浮球」，默认开（`config.shake_ball`）。快速左右或上下大幅晃动鼠标三个来回，球出现在当前屏幕正中央；点球开始录音，再点完成，右键取消。山谷正在处理上一段录音时不呼出。
- 球和快捷键的录音胶囊都能按住波形拖动。原输入框失去焦点时，结果改成结果条：左侧可拖动，点开看全文。
- 2026-12-16 按现有代码补记（之前没有条目）。

## 启动

- **开机自启动，默认开**（用户 2026-12-16 定：重启后山谷没起来）：正式版每次启动把自己（带引号的完整路径）写进 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 的 `Valley` 项，登录后只在托盘启动、不弹窗口；设置 → 系统与关于里可以关，关了就删这一项。调试版不写。

## 历史与花费

- 历史只存文字和诊断，不存音频；双录时播放直接读 Typeless 的录音。
- 每次整理记 DeepSeek 返回的 token（缓存命中 / 未命中 / 输出），按官网价估算花费写进 `meta_json.deep_usage`。价格表在 `polish.rs deepseek_offpeak_price`，2026-12-15 核对；改价时同步改 `Insights.tsx` 的 `PRICE_DATE`。
- 洞察页（默认首页）只用本机历史库的真实数据：字数、时长、每分钟字数、活跃热力图、近 30 天趋势、DeepSeek 花费，以及「转录耗时对比」（2026-12-23 加：山谷取 `meta_json.total_ms`/`asr_ms`/`polish_ms`，Typeless 在隐藏跟录吞粘贴时无锁记录精确 `typeless_paste_ms`，其余历史只读同步 `typeless.db` 的 `updated_at − created_at − duration` 与 `app_version` 作为趋势推算；历史页双录卡片同步展示单条耗时差）。不算“节省时间”（要假设打字速度，属于编造）。

## 组件库与界面架构（2026-12-23 Bento 视觉与 Alight 0.1.1 升级）

- 全面移除 `app/src/components/liquid-glass/`（20,613 行）与 `@ui-sdk/*`，切换为自研 **`@alightjs/core@0.1.1` + `@alightjs/react@0.1.1`**（[lingcang728/Alight](https://github.com/lingcang728/Alight)）。`0.1.1` 修复 `@alightjs/react` 外部化正则导致重复打包 `@alightjs/core` 实例的问题，并补齐 `SegmentTrack` 快切无来回飞跳、`CardDeck` Coverflow 居中展开零重影无裁切、`GlassMenu` 按住拖选与跟手收起、`revealTheme` 连切即时中断并从新按钮中心扩散。
- **CSS 层叠分层**：`styles.css` 显式把 `@alightjs/core/styles.css` 与所有自定义组件类收归 `@layer components`，彻底避免未分层规则吞掉 Tailwind v4 工具类（根治胶囊结果卡 `items-stretch` 失效爆框与按钮高低不齐）。
- **产品心智去脚手架化**：全站改为开阔画布 Bento 分卡组与「晨雾青谷 / 沉稳岩灰（深松青低饱和 `#2c7a5f` / `#57a688`）」双主题材质；`洞察` 中「Typeless 对比实验室」按是否检测到本机安装 Typeless 自动决定默认状态（已装默认展开、未装默认收起，手动切换后记住偏好）；`历史` 默认纯净按日流式滚动（每批 24 条），归因统计/同步/Agent 摘要收敛至「双录实验室」抽屉且不放重复分段条。
- **统一词典免重启热更新**：磁盘改为单一 `words.json`（含词条、语境提示组与待确认建议，由 `valley-store` 管理，旧三文件留作备份）；提供 `get_words` / `save_word` / `set_word_state` / `delete_word` / `save_context_group` / `delete_context_group` 热重载命令；前端 UI 统一呈现为「我的词库 / 语境提示组 / 已忽略」（删除真正移除生效词并留墓碑，分批渲染 + 单一按需行内编辑）。
- **设置页 Coverflow 表面与详情一致**：5 张大卡全部统一 `narrow: true` 居中展开；`系统与关于` 中 `Typeless 协同` / `录音` 改为行内 `SegmentTrack` 并在封面同步展示当前交互状态；`胶囊预览` 封面默认自动轮播 6 态（配 6 段进度条），点开后使用 Liquid Glass（`SegmentTrack variant="glass"`）在假桌面实时预览全部 6 态。
- **按前台应用自动切换整理风格**：新增 `PolishStyle`（`general` / `agent` / `chat` / `formal` / `faithful`）与 `app_rules` 预设（编程与 Agent / 即时聊天 / 文档与正式写作）；`<style>` 仅在非默认场景下附加于用户消息 `<input>` 之前，固定系统提示与 4 组 few-shot 前缀，保证 DeepSeek Prefix Cache 100% 命中。
- **桌面胶囊结果卡与改词撤销条**：独立 `.capsule-result-card`，Rust `panel_size` 扩至收起 `(424, 84)` / 展开 `(476, 256)`，支持弹性形变与复制勾勾反馈；改词自动学习提示条动态加宽（320～560 px）承载 `已将 X 改为 Y` 与原位 `撤销` 按钮。
