"""200 条长短对半本人测试集（100 条长对话 >=25s + 100 条短对话 3~15s）完整评测工具。

支持：
  1. build  : 从本机带原音的历史中抽 100 长 + 100 短，永久归档至 eval\\corpus\\bench_ls200
  2. asr    : 串行跑生产 valley.exe --engine（自动复用 bench200 已有缓存，>28s 按能量低谷切段）
  3. mine   : 从 200 条 ASR vs Typeless 差异中自动提取高频中英文错词/同音误听
  4. report : 输出长 100 / 短 100 / 总计 200 三维量化对照表（相似度、参考覆盖、分段/列表对齐、护栏退回、润色改偏、延迟）
整理评测改用 local_loop.py polish-bench（云端）；本地 Qwen 润色 2026-12-15 已删。
"""
import argparse
from collections import Counter
from contextlib import closing
import difflib
import json
import os
from pathlib import Path
import random
import re
import shutil
import sqlite3
import subprocess
import sys
import time

sys.path.insert(0, str(Path(__file__).resolve().parent))
import diagnose_history as diag  # noqa: E402
import personal_bench as pb  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
DB = DATA / "history.sqlite3"
TYPELESS_REC = Path(os.environ["APPDATA"]) / "Typeless.exe" / "Recordings"
LS_DIR = Path(__file__).resolve().parent / "corpus" / "bench_ls200"
OLD_ASR_CACHE = Path(__file__).resolve().parent / "corpus" / "bench200/asr_raw.jsonl"

# ------------------------------------------------------------------ 1. 构建 100 长 + 100 短

def is_valid_ogg(path: Path) -> bool:
    try:
        if not path.is_file() or path.stat().st_size < 1200:
            return False
        data = path.read_bytes()
        return (
            data[:4] == b"OggS"
            and data[28:36] == b"OpusHead"
            and any(p[5] & 4 for p in [data[i : i + 6] for i in range(max(0, len(data) - 65536), len(data) - 5) if data[i : i + 4] == b"OggS"])
        )
    except OSError:
        return False


def cmd_build(bench_dir: Path, seed: int) -> None:
    rng = random.Random(seed)
    clips_dir = bench_dir / "audio"
    clips_dir.mkdir(parents=True, exist_ok=True)

    with closing(sqlite3.connect(DB.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        rows = db.execute(
            """SELECT id, started, ms, body FROM entries
               WHERE source='typeless' AND kind='voice_transcript'
                 AND has_audio=1 AND length(trim(body)) >= 6
               ORDER BY started DESC"""
        ).fetchall()

    long_pool = []
    short_pool = []
    for r in rows:
        ogg = TYPELESS_REC / f"{r['id']}.ogg"
        if not (ogg.is_file() and ogg.stat().st_size > 1200):
            continue
        item = dict(r)
        item["ogg"] = ogg
        # 过滤掉 Typeless 自己截断的极端坏样本（如 30s 录音却只有 <15 字）
        chars = len(re.sub(r"\s+", "", item["body"]))
        if item["ms"] >= 25000 and item["ms"] <= 130000 and chars >= 45:
            long_pool.append(item)
        elif 3000 <= item["ms"] <= 15000 and chars >= 6:
            short_pool.append(item)

    def stratified_pick(pool: list[dict], n: int) -> list[dict]:
        # 一半从近 2500 条抽（贴近当前口癖/项目词），一半从全量抽（保证泛化），抽样时验证 Ogg 完整
        cut = min(len(pool), 1200)
        recent = list(pool[:cut])
        older = list(pool[cut:])
        rng.shuffle(recent)
        rng.shuffle(older)
        half = n // 2
        chosen: list[dict] = []
        used: set[str] = set()
        for src, target in ((recent, half), (older, n)):
            for x in src:
                if len(chosen) >= target:
                    break
                if x["id"] in used or not is_valid_ogg(x["ogg"]):
                    continue
                used.add(x["id"])
                chosen.append(x)
        if len(chosen) < n:
            for x in recent + older:
                if len(chosen) >= n:
                    break
                if x["id"] in used or not is_valid_ogg(x["ogg"]):
                    continue
                used.add(x["id"])
                chosen.append(x)
        return chosen[:n]

    picked_long = [{**x, "stratum": "long"} for x in stratified_pick(long_pool, 100)]
    picked_short = [{**x, "stratum": "short"} for x in stratified_pick(short_pool, 100)]
    picked = picked_long + picked_short

    lines = []
    copied = 0
    for idx, item in enumerate(picked):
        dest = clips_dir / f"{item['id']}.ogg"
        if not dest.exists():
            shutil.copy2(item["ogg"], dest)
            copied += 1
        rec = {
            "idx": idx,
            "id": item["id"],
            "stratum": item["stratum"],
            "started": item["started"],
            "ms": item["ms"],
            "reference": item["body"],
            "audio": f"audio/{item['id']}.ogg",
        }
        lines.append(json.dumps(rec, ensure_ascii=False))

    (bench_dir / "manifest.jsonl").write_text("\n".join(lines) + "\n", encoding="utf-8")
    l_min = sum(x["ms"] for x in picked_long) / 60000.0
    s_min = sum(x["ms"] for x in picked_short) / 60000.0
    print(
        f"Built {len(picked)} clips in {bench_dir} (copied={copied}) | "
        f"long=100 ({l_min:.1f} min, avg {l_min*60/100:.1f}s) | "
        f"short=100 ({s_min:.1f} min, avg {s_min*60/100:.1f}s)"
    )


# ------------------------------------------------------------------ 2. 串行 ASR（复用缓存）

def cmd_asr(bench_dir: Path) -> None:
    manifest = [json.loads(l) for l in (bench_dir / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    cache: dict[str, dict] = {}
    for p in (OLD_ASR_CACHE, bench_dir / "asr_raw.jsonl"):
        if p.is_file():
            for l in p.read_text(encoding="utf-8").splitlines():
                if l.strip():
                    r = json.loads(l)
                    if r.get("asr_ok") and r.get("raw_asr"):
                        cache[r["id"]] = r

    todo = [m for m in manifest if m["id"] not in cache]
    print(f"Total={len(manifest)} | cache_hit={len(manifest)-len(todo)} | to_transcribe={len(todo)}", flush=True)

    proc = None
    if todo:
        proc = subprocess.Popen(
            [str(pb.VALLEY_EXE), "--engine", str(pb.ASR_RUNTIME), str(pb.ASR_MODEL)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
    try:
        if proc is not None:
            ready = pb.read_engine_reply(proc)
            if not ready.get("ready"):
                raise RuntimeError(f"ASR init failed: {ready}")
            print(f"Engine ready in {ready.get('ms')} ms", flush=True)

        results = []
        t0 = time.perf_counter()
        done = 0
        for i, item in enumerate(manifest):
            if item["id"] in cache:
                c = cache[item["id"]]
                raw_asr, asr_ms, ok, err = c["raw_asr"], c["asr_ms"], True, ""
            else:
                assert proc is not None
                try:
                    raw_asr, asr_ms, ok, err = pb.transcribe_clip(proc, bench_dir / item["audio"], i)
                except Exception as exc:
                    raw_asr, asr_ms, ok, err = "", 0, False, str(exc)
                done += 1
                if done % 25 == 0 or done == len(todo):
                    print(f"  ASR [{done:3d}/{len(todo)}] elapsed={time.perf_counter()-t0:.1f}s", flush=True)
            sim, cov = diag.sim_and_cov(raw_asr, item["reference"])
            results.append({
                **item,
                "raw_asr": raw_asr,
                "asr_ms": asr_ms,
                "asr_ok": ok,
                "asr_error": err,
                "raw_sim": round(sim, 3),
                "raw_cov": round(cov, 3),
            })
            if done and done % 25 == 0:
                (bench_dir / "asr_raw.jsonl").write_text(
                    "\n".join(json.dumps(r, ensure_ascii=False) for r in results) + "\n", encoding="utf-8"
                )

        (bench_dir / "asr_raw.jsonl").write_text(
            "\n".join(json.dumps(r, ensure_ascii=False) for r in results) + "\n", encoding="utf-8"
        )
        for st in ("long", "short"):
            sub = [r for r in results if r["stratum"] == st]
            print(
                f"  {st:6s} n={len(sub):3d} avg_raw_sim={sum(x['raw_sim'] for x in sub)/len(sub)*100:.1f}% "
                f"avg_raw_cov={sum(x['raw_cov'] for x in sub)/len(sub)*100:.1f}%"
            )
    finally:
        if proc is not None:
            if proc.stdin:
                try:
                    proc.stdin.close()
                except OSError:
                    pass
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


# ------------------------------------------------------------------ 3. 自动挖掘中英文高频误听

def cmd_mine(bench_dir: Path) -> None:
    rows = [json.loads(l) for l in (bench_dir / "asr_raw.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    latin_missed = Counter()
    cn_subs = Counter()
    for r in rows:
        raw, ref = r["raw_asr"], r["reference"]
        raw_l = raw.lower()
        for m in pb.LATIN_RE.finditer(ref):
            w = m.group(0)
            if len(w) >= 3 and w.lower() not in raw_l:
                latin_missed[w] += 1
        # 用 SequenceMatcher 抓 2~4 字中文精确替换对（等长替换大概率是同音/近音误听！）
        a = re.sub(r"[\s，。！？、；：,.!?;:（）()【】\[\]“”\"'—…·\-]", "", raw)
        b = re.sub(r"[\s，。！？、；：,.!?;:（）()【】\[\]“”\"'—…·\-]", "", ref)
        sm = difflib.SequenceMatcher(None, a, b, autojunk=False)
        for tag, i1, i2, j1, j2 in sm.get_opcodes():
            if tag == "replace":
                sa, sb = a[i1:i2], b[j1:j2]
                if 2 <= len(sa) <= 5 and abs(len(sa) - len(sb)) <= 1 and sa.lower() != sb.lower():
                    # 至少一方含中文或拉丁字母
                    if any("\u4e00" <= c <= "\u9fff" for c in sb) or any(c.isascii() and c.isalpha() for c in sb):
                        cn_subs[(sa, sb)] += 1

    print("=== Top 30 missed Latin terms in 200 clips ===")
    for w, c in latin_missed.most_common(30):
        print(f"  {c:3d}  {w}")
    print("\n=== Top 40 recurring short substitutions (Cohere -> Typeless) ===")
    for (sa, sb), c in cn_subs.most_common(40):
        if c >= 2:
            print(f"  {c:3d}  {sa}  ->  {sb}")
    out = {
        "latin_missed": latin_missed.most_common(60),
        "recurring_subs": [{"wrong": sa, "right": sb, "count": c} for (sa, sb), c in cn_subs.most_common(120) if c >= 2],
    }
    (bench_dir / "mined_errors.json").write_text(json.dumps(out, ensure_ascii=False, indent=2), encoding="utf-8")


# ------------------------------------------------------------------ 4. 升级版候选召回 + 护栏 + Prompt Profiles

CONTEXT_HINTS = [
    (["录音", "听写", "转写", "转录", "转落", "专入", "转入", "双录", "认测", "润色", "山谷", "山格", "闪谷", "三口", "typescript", "tablet", "tabular", "tablist", "type list", "typelist"],
     ["Typeless", "山谷Valley", "深度润色", "自然整理", "转录", "双录"]),
    (["页脚", "夜角", "页眉", "居中", "聚中", "字号", "排版", "标题", "表格"],
     ["页脚", "居中", "排版"]),
    (["相似", "像素度", "覆盖", "延迟", "护栏", "退回", "分段"],
     ["相似度", "覆盖率", "延迟", "护栏", "分段"]),
    (["轻声", "精神", "增益", "正义", "底噪", "缔造", "分贝", "db", "麦克风"],
     ["轻声", "增益", "底噪"]),
]


def extra_context_terms(text: str) -> list[str]:
    low = text.lower()
    out: list[str] = []
    for triggers, terms in CONTEXT_HINTS:
        if any(t in low for t in triggers):
            for term in terms:
                if term not in out:
                    out.append(term)
    return out


def dict_hits_and_cands(text: str, rules: list[tuple[re.Pattern, str]], use_extra: bool) -> tuple[str, list[str]]:
    draft, hits = pb.apply_dict(pb.normalize_text(text), rules)
    terms = list(hits)
    if use_extra:
        for t in extra_context_terms(draft):
            if t not in terms:
                terms.append(t)
    return draft, terms


def summarize(rows: list[dict]) -> dict:
    n = max(1, len(rows))
    c = Counter(r["verdict"]["tag"] for r in rows)
    avg_sim = sum(r["verdict"]["similarity"] for r in rows) / n
    avg_cov = sum(r["verdict"]["ref_coverage"] for r in rows) / n
    avg_ms = sum(r["polish_ms"] for r in rows) / n
    fbs = sum(1 for r in rows if r["used_fallback"])
    multi = sum(1 for r in rows if r["paragraphs"] > 1)
    ref_multi = sum(1 for r in rows if r["ref_paragraphs"] > 1)
    para_align = sum(1 for r in rows if (r["paragraphs"] > 1) == (r["ref_paragraphs"] > 1)) / n
    lists = sum(1 for r in rows if r["has_list"])
    ref_lists = sum(1 for r in rows if r["ref_list"])
    return {
        "n": len(rows), "sim": avg_sim, "cov": avg_cov, "ms": avg_ms,
        "drift": c["polish_drift"], "fb": fbs, "asr": c["asr_gap"],
        "style": c["style_diff"], "match": c["match"],
        "multi": multi, "ref_multi": ref_multi, "para_align": para_align,
        "lists": lists, "ref_lists": ref_lists,
    }


def cmd_report(bench_dir: Path, profiles: list[str]) -> None:
    for scope_label, predicate in [("总计 200 条", lambda r: True), ("长对话 100 条 (≥25s)", lambda r: r["stratum"] == "long"), ("短对话 100 条 (3~15s)", lambda r: r["stratum"] == "short")]:
        print(f"\n### {scope_label}")
        print("| 方案 | 均相似 | 参考覆盖 | 润色改偏 | 护栏退回 | 基本一致 | 均延迟ms | 多段(参考) | 分段一致 | 列表(参考) |")
        print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
        for name in profiles:
            p = bench_dir / f"polish_{name}.jsonl"
            if not p.is_file():
                continue
            rows = [json.loads(l) for l in p.read_text(encoding="utf-8").splitlines() if l.strip()]
            sub = [r for r in rows if predicate(r)]
            if not sub:
                continue
            s = summarize(sub)
            print(
                f"| {name} | {s['sim']*100:.1f}% | {s['cov']*100:.1f}% | {s['drift']} | {s['fb']} | "
                f"{s['match']}/{s['n']} | {s['ms']:.0f} | {s['multi']}({s['ref_multi']}) | "
                f"{s['para_align']*100:.0f}% | {s['lists']}({s['ref_lists']}) |"
            )


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bench-dir", type=Path, default=LS_DIR)
    sub = parser.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("--seed", type=int, default=2026)
    sub.add_parser("asr")
    sub.add_parser("mine")
    r = sub.add_parser("report")
    r.add_argument("profiles", nargs="+")
    args = parser.parse_args()

    if args.cmd == "build":
        cmd_build(args.bench_dir, args.seed)
    elif args.cmd == "asr":
        cmd_asr(args.bench_dir)
    elif args.cmd == "mine":
        cmd_mine(args.bench_dir)
    elif args.cmd == "report":
        cmd_report(args.bench_dir, args.profiles)


if __name__ == "__main__":
    main()
