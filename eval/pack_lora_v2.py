"""把 DeepSeek 蒸馏出的合格标签打包成 LoRA v2 训练集（Colab notebook 直接读）。

和生产逐字对齐（polish.rs）：
- system = TIDY_SYSTEM，0-shot（生产在 v2 达标后去掉 3 个示例）；
- user = [<previous>上一块末尾 48 字</previous>\\n] + <terms>a, b</terms>\\n<input>块</input>（format_user_msg + context.prompt_parts）；
- assistant = <output>整理稿</output>。

配比（docs/decisions.md 第 2 步）：
- 蒸馏样本：train5000/distill.jsonl 里护栏通过的块；其中「给了错词提示、原文就该保留」的天然负样本照收。
- 恒等样本约 15%：已经干净的句子（标签改回识别式半角标点、去掉中英空格）→ 原样输出，教模型别乱改。
标签统一「中英之间留空格」（TIDY_SYSTEM 第 4 条和示例都这么写），词典词和提示词内部不拆。

用法：python -I pack_lora_v2.py [--identity 0.15] [--out-dir G:/ValleyCorpus/colab_lora/v2]
"""
from __future__ import annotations

import argparse
import gzip
import json
import random
import re
import sys
from collections import Counter
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import distill_targets as dt  # noqa: E402
import local_loop as ll  # noqa: E402

ROOT = HERE.parent
CORPUS = dt.CORPUS
BENCH_MANIFEST = Path("G:/ValleyCorpus/bench_ls200/manifest.jsonl")
DICT_FILES = [ROOT / "app/src/data/typeless-dictionary.json", ROOT / "app/src/data/seed-aliases.json"]
PREV_CHARS = 48  # context.rs TidyContext::remember

CJK = r"\u3400-\u9fff\uf900-\ufaff"
# 至少两个字母的英文词（可带数字和 .+#-），单字母（G盘、B站）不拆
LATIN = r"[A-Za-z][A-Za-z0-9.+#\-]*[A-Za-z0-9]"
RE_CJK_LATIN = re.compile(rf"([{CJK}])({LATIN})")
RE_LATIN_CJK = re.compile(rf"({LATIN})([{CJK}])")
RE_SPACE_BETWEEN = re.compile(rf"(?<=[{CJK}]) +(?=[A-Za-z0-9])|(?<=[A-Za-z0-9]) +(?=[{CJK}])")
ASR_PUNCT = str.maketrans({"，": ",", "？": "?", "！": "!", "：": ":", "；": ";"})


def load_dict_terms() -> set[str]:
    terms: set[str] = set()

    def walk(v):
        if isinstance(v, str):
            if re.search(r"[A-Za-z]", v) and re.search(rf"[{CJK}]", v):
                terms.add(v)
        elif isinstance(v, dict):
            for x in v.values():
                walk(x)
        elif isinstance(v, list):
            for x in v:
                walk(x)

    for p in DICT_FILES:
        walk(json.loads(p.read_text(encoding="utf-8")))
    return terms


def space_cjk_latin(text: str, protected: set[str]) -> str:
    """中文和英文词之间补一个空格；中英混写的词典词 / 提示词（山谷Valley）整体保护不拆。"""
    keep = sorted((t for t in protected if t and t in text), key=len, reverse=True)
    slots: list[str] = []

    def stash(m: re.Match) -> str:
        slots.append(m.group(0))
        return f"\x00{len(slots) - 1}\x00"

    if keep:
        text = re.sub("|".join(map(re.escape, keep)), stash, text)
    text = RE_CJK_LATIN.sub(r"\1 \2", text)
    text = RE_LATIN_CJK.sub(r"\1 \2", text)
    return re.sub(r"\x00(\d+)\x00", lambda m: slots[int(m.group(1))], text)


def asr_style(text: str) -> str:
    """把干净稿改回识别输出的样子：半角逗号问号、中英之间不留空格。"""
    return RE_SPACE_BETWEEN.sub("", text.translate(ASR_PUNCT))


def user_msg(chunk: str, terms: list[str], previous: str) -> str:
    head = f"<previous>{previous}</previous>\n" if previous else ""
    body = f"<terms>{', '.join(terms)}</terms>\n<input>{chunk}</input>" if terms else f"<input>{chunk}</input>"
    return head + body


def tail(text: str) -> str:
    return text[-PREV_CHARS:].replace("<", " ").replace(">", " ")


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--identity", type=float, default=0.15, help="恒等样本占最终训练集的比例")
    ap.add_argument("--out-dir", default="G:/ValleyCorpus/colab_lora/v2")
    ap.add_argument("--seed", type=int, default=2026)
    args = ap.parse_args()

    system = ll.extract_rust_const("TIDY_SYSTEM")
    held_out = {json.loads(l)["id"] for l in BENCH_MANIFEST.read_text(encoding="utf-8").splitlines() if l.strip()}
    jobs = {j["key"]: j for j in dt.build_jobs(CORPUS, 0.35)}
    last: dict[str, dict] = {}
    for line in (CORPUS / "distill.jsonl").read_text(encoding="utf-8").splitlines():
        if line.strip():
            r = json.loads(line)
            last[r["key"]] = r
    by_id_k = {(r["id"], r["k"]): r for r in last.values()}
    dict_terms = load_dict_terms()

    guard = ll.RustGuard()
    rows, stats = [], Counter()
    try:
        for key, r in sorted(last.items()):
            if not r.get("ok"):
                stats["skip_rejected"] += 1
                continue
            if r["id"] in held_out:
                raise SystemExit(f"LEAK: {r['id']} 在 bench_ls200 里")
            job = jobs[key]
            target = space_cjk_latin(r["target"], dict_terms | {t for t in job["terms"] if "→" not in t})
            if target != r["target"]:
                stats["spaced"] += 1
                if dt.judge(guard, job, target):  # 补空格后仍须过同一把护栏
                    stats["skip_spacing_guard"] += 1
                    continue
            prev = ""
            if r["k"] > 0:
                p = by_id_k.get((r["id"], r["k"] - 1))
                # 生产里上一块过了护栏就记整理稿，被退回就记原文
                prev = tail(p["target"] if p and p.get("ok") else (jobs.get(f"{r['id']}#{r['k'] - 1}") or {}).get("input", ""))
            pairs = [t for t in job["terms"] if "→" in t]
            kind = "distill"
            if asr_style(target).replace(" ", "") == r["input"].replace(" ", ""):
                kind = "identity"
            elif any(t.split("→", 1)[0] in r["input"] and t.split("→", 1)[0] in target for t in pairs):
                kind = "keep_hint"
            rows.append({
                "id": r["id"], "key": key, "stratum": r["stratum"], "kind": kind,
                "chunk": r["input"], "terms": job["terms"], "previous": prev, "target": target,
            })
    finally:
        guard.close()

    rng = random.Random(args.seed)
    natural = sum(1 for x in rows if x["kind"] == "identity")
    want = max(0, round(args.identity * len(rows) / (1 - args.identity)) - natural)
    pool = [x for x in rows if x["kind"] == "distill" and len(x["target"]) >= 8]
    for x in rng.sample(pool, min(want, len(pool))):
        rows.append({**x, "key": x["key"] + "#id", "kind": "identity_made", "chunk": asr_style(x["target"])})

    seen, out = set(), []
    for x in rows:
        sig = (x["chunk"], x["previous"])
        if sig in seen:
            stats["skip_dup"] += 1
            continue
        seen.add(sig)
        out.append({
            "id": x["id"], "key": x["key"], "stratum": x["stratum"], "kind": x["kind"],
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user_msg(x["chunk"], x["terms"], x["previous"])},
                {"role": "assistant", "content": f"<output>{x['target']}</output>"},
            ],
        })
    rng.shuffle(out)

    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    body = "".join(json.dumps(x, ensure_ascii=False) + "\n" for x in out)
    (out_dir / "valley_tidy_train_v2.jsonl").write_text(body, encoding="utf-8")
    with gzip.open(out_dir / "valley_tidy_train_v2.jsonl.gz", "wt", encoding="utf-8") as f:
        f.write(body)

    kinds = Counter(x["kind"] for x in out)
    strata = Counter(x["stratum"] for x in out)
    lens = sorted(len(x["messages"][1]["content"]) + len(x["messages"][2]["content"]) for x in out)
    summary = {
        "samples": len(out), "kinds": dict(kinds), "strata": dict(strata),
        "with_previous": sum(1 for x in out if x["messages"][1]["content"].startswith("<previous>")),
        "with_terms": sum(1 for x in out if "<terms>" in x["messages"][1]["content"]),
        "chars_user+assistant_p50_p95_max": [lens[len(lens) // 2], lens[int(len(lens) * 0.95)], lens[-1]],
        "system_chars": len(system), "stats": dict(stats),
    }
    (out_dir / "pack_summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(summary, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
