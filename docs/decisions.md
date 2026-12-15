# 山谷 Valley · 现行已定决定

只记现在生效的决定和定下它的日期。过时的整段删掉，不留历史（历史看 git）。界面和干活规矩在根目录 `AGENTS.md`。

## 目标

完全替代 Typeless：准确率交给本地，云端只做排版。

## 识别与润色

| 项 | 决定 | 日期 |
| --- | --- | --- |
| ASR | 保持 Cohere Transcribe 2.0（transcribe.cpp，CUDA）。不换 Qwen3-ASR，也不加第二个识别模型。 | 2026-12-15 |
| 长口述切段 | 切段时往前带 1.2 s（60 帧）重叠，拼接时用文本重叠去重（`text::drop_overlap`），防止切口处吞音节。 | 2026-12-15 |
| 自然整理（默认） | 本地 Qwen3.5-4B + LoRA，按 420 字切块，过护栏（`polish.rs guard`）。 | 2026-12-15 |
| 深度润色 | 暂时保持现状（DeepSeek 整段润色）。等 LoRA v2 在 `bench_ls200` 上追平 deep-cb，再改成“本地先整理，DeepSeek 只分段排版、不改用词”。 | 2026-12-15 |
| LoRA v2 训练数据 | 允许一次性把约 5,000 条（本地 ASR 原文 + Typeless 参考）发给 DeepSeek 离线造标签。运行时 0 云端。key 只从本机 `config.json` 读，不写进任何文件或日志。 | 2026-12-15 |
| LoRA v2 语料 | 2026-12-15 已完成：`G:\ValleyCorpus\train5000`（4,841 条，排除 bench_ls200，带切段重叠的识别），`eval/distill_targets.py` 蒸馏出 3,801 块合格标签（共 4,985 块，护栏或续写检查拦下 1,184），花费 ¥2.87（闲时）。DeepSeek 调用必须关思考（`thinking: disabled`），否则 deepseek-flash 会先推理，慢且贵。`eval/pack_lora_v2.py` 打包成 3,983 条（蒸馏 3,161、提示词该保留 162、恒等 660≈17%、带 `<previous>` 207），格式与生产逐字对齐但为 **0-shot**：v2 评测和上线都要同时去掉 `tidy_messages` 的 3 个示例。训练用 `G:\ValleyCorpus\colab_lora\v2\` 的 notebook（Drive 目录 `ValleyLoRA_v2`，1 epoch）。v2 实际在 AutoDL 训练（`train_v2_autodl_4090.py`，参数同 notebook）。bench_ls200（asr_v3_overlap，0-shot）：v2@1.0 cer_core 27.27 / term_recall 86.24 / 退回 32；v2@0.7 28.08 / 86.03 / 32；v1@0.4 28.51 / 85.15 / 65；deep-cb 24.50 / 82.97 / 1。短句已持平 deep-cb（13.56 vs 13.74），差距在长句（40.98 vs 35.26），长句退回主因是英文词增删。**2026-12-15 已上线**：`runtime/polish/valley-tidy-lora.gguf` 换成 v2（v1 备份为 `valley-tidy-lora-v1-20261214.gguf`），`polish.rs` 默认强度 1.0（`VALLEY_LORA_SCALE` 可覆盖）、`tidy_messages` 改 0-shot（示例常量已删）。 | 2026-12-15 |
| 显存 | 8 GB 只放识别 + 润色两个模型，不加第三个。 | 2026-12-10 |

## 评测

- 集合：`bench_ls200`（200 条独立集，不进训练）。
- 指标：`cer_core`（两边去口癖、去标点、数字归一后的字错率）、`term_recall`（参考稿里词典词和 3 字母以上英文词的命中率），与旧的 sim/cov 并列输出。`python -I eval/local_loop.py score` 只读已有 JSONL 重新打分。
- 2026-12-15 重新打分结论：本地 LoRA（s0.40）的 term_recall 85.6 已高于 deep-cb 的 83.0；DeepSeek 赢在去掉重复和改口（长句 cer_core 35.3 对 42.5）以及几乎不被护栏退回。所以 LoRA v2 的标签要学 DeepSeek 删重复、删改口，但不分段、不列点、不意译。
- 2026-12-15 新护栏实测（评测改用生产 Rust 护栏 `valley.exe --guard`）：LoRA s0.40 退回 65/200、sim 79.9、cer_core 28.5、term_recall 85.2；deep-cb 退回 1/200、sim 83.6、cer_core 24.5。旧的“退回 42”是 Python 仿写护栏漏了英文词增删检查，按生产护栏重查约 68，所以这轮没有变差。切段重叠在 bench 上持平（cer_core 28.10→28.06，样本多为 1～2 段）。现在退回第一大原因是英文词增删（49 次），里面误杀和真改坏各占一部分，不能一刀切放宽。

## 学词

- 两个字以上的词，第一次更正就直接生效，胶囊提示“已学会 A → B”，可撤销（2026-12-15，取代“第二次才收”）。
- 单字、整句重写、和已有词冲突的更正进「待确认」，不自动生效。
- 读不到输入框或改动被过滤时，只记原因到 `learn.log`（不记字段内容）。2026-12-15 起每个退出点都记（找不到焦点、离开输入框、超过 6 处、算重写、纯增删等），日志在 `%LOCALAPPDATA%\local.valley.voice\logs\learn.log`。
- **影子双录也学词**（用户 2026-12-15 定，走“山谷自己盯输入框”，不调 Typeless 私有接口）：开录时记下输入框全文，收尾后 30 秒内等输入框多出一段、和山谷结果字重合 ≥ 5 成，就当作 Typeless 刚粘贴的文字，照普通听写观察 60 秒改词。原因：Typeless 的词典（全是它从改词自动学的 `auto`）存在云端 `api.typeless.com`，本机库不存改后文字。
- 个人用词表同音提示（`eval/vocab_hints.py`，第①层）2026-12-15 在 bench_ls200 实测无净收益（cer_core 27.27→27.86，好 14 条坏 13 条），不上线。

## 历史与花费

- 历史只存文字和诊断，不存音频；双录时播放直接读 Typeless 的录音。
- 每次深度润色记 DeepSeek 返回的 token（缓存命中 / 未命中 / 输出），按官网价估算花费写进 `meta_json.deep_usage`。价格表在 `polish.rs deepseek_offpeak_price`，2026-12-15 核对；改价时同步改 `Insights.tsx` 的 `PRICE_DATE`。
- 洞察页（听写 → 模式卡 → 洞察）只用本机历史库的真实数据：字数、时长、每分钟字数、活跃热力图、近 30 天趋势、DeepSeek 花费。不算“节省时间”（要假设打字速度，属于编造）。

## 组件库

- `app/src/components/liquid-glass/` 原样拷贝自 bilalgursen/liquid-glass，2026-12-10 逐文件核对无本地改动。原库提交号当时没记，下次升级时补上。
