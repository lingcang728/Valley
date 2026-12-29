"""山谷 Valley 识别与整理评测（bench_ls200，200 条：长短各 100）。

子命令（一次只跑一个重活，asr-bench 和 polish-bench 都是重活）：
  asr-bench    : 用正式版代码重跑 200 条识别（Rust 测试 golden_replay：切段、重叠、识别、文字处理都是生产函数）；
                 --model 换识别模型（写进临时数据目录的 config.json 的 asr_model）
  polish-bench : 把 asr-bench 记下的各段原文交给 `valley.exe --pipeline` 走整理（DeepSeek，生产 deep 档，
                 词典和接口读本机数据目录）；统一使用生产灾难熔断护栏 `guard::check_deep`
                 （注：bench_ls200 离线重放不含实时屏幕上下文；带屏幕短句回归另见 `eval/short_regression.py`）
  score        : 算 sim / cer_core / term_recall / 退回数（只读已有结果，不跑模型）
文字处理不再在 Python 里仿写（阶段 2，2026-12-16）。
"""
from __future__ import annotations

import argparse
import difflib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "eval"))
import bench_long_short as bls  # noqa: E402
import diagnose_history as diag  # noqa: E402
from golden import TAURI, to_wav  # noqa: E402
from run_eval import spoken_numbers  # noqa: E402

DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
LS_DIR = Path(__file__).resolve().parent / "corpus" / "bench_ls200"
VALLEY_EXE = Path(os.environ.get("VALLEY_EXE", ROOT / "app" / "release" / "valley.exe"))
DICT_FILES = ["words.json", "dictionary-v2.json", "learned.json", "vocab.json"]


def norm_cmp(s: str) -> str:
    return re.sub(r"[\s，。！？、；：,.!?;:（）()「」“”\"'—…\-]+", "", s).lower()


def sim_cov(a: str, b: str) -> tuple[float, float]:
    na, nb = norm_cmp(a), norm_cmp(b)
    if not nb:
        return 1.0, 1.0
    m = difflib.SequenceMatcher(None, na, nb)
    matched = sum(blk.size for blk in m.get_matching_blocks())
    return m.ratio(), matched / max(1, len(nb))


# ------------------------------------------------------------------ 准确率指标（与 Typeless 的风格差异无关）
# sim/cov 比的是和 Typeless 改写稿像不像，风格不同也会扣分。下面两个只看“字对不对、词对不对”：
#   cer_core    两边去口癖、去标点、数字统一读法、折叠口吃后的字错率（基于对齐操作，近似编辑距离）
#   term_recall 参考稿出现的词典词 / 英文专名，在输出里也写对的比例（整个集合的微平均）

def core_text(text: str) -> str:
    return metric_content(spoken_numbers(text))


def cer_core(hyp: str, ref: str) -> float:
    h, r = core_text(hyp), core_text(ref)
    if not r:
        return 0.0
    m = difflib.SequenceMatcher(None, h, r, autojunk=False)
    errs = sum(max(i2 - i1, j2 - j1) for tag, i1, i2, j1, j2 in m.get_opcodes() if tag != "equal")
    return errs / len(r)


_TERM_CACHE: list[str] | None = None


def dictionary_terms() -> list[str]:
    global _TERM_CACHE
    if _TERM_CACHE is None:
        data = ROOT / "app" / "src" / "data"
        # 个人词典原件只留在本机 eval/corpus/，不进 git；没有时只用内置别名。
        personal = ROOT / "eval" / "corpus" / "typeless-dictionary.json"
        terms = {e["term"] for e in json.loads(personal.read_text(encoding="utf-8"))["entries"]} if personal.exists() else set()
        terms |= {e["canonical"] for e in json.loads((data / "seed-aliases.json").read_text(encoding="utf-8"))["entries"]}
        _TERM_CACHE = sorted({t for t in terms if len(t.strip()) >= 2}, key=len, reverse=True)
    return _TERM_CACHE


def _term_key(s: str) -> str:
    return re.sub(r"\s+", "", s).lower()


def ref_terms(ref: str) -> set[str]:
    key = _term_key(ref)
    found = {_term_key(t) for t in dictionary_terms() if _term_key(t) in key}
    found |= {w.lower() for w in re.findall(r"[A-Za-z][A-Za-z0-9.+\-]{2,}", ref)}
    return found


def term_hits(hyp: str, ref: str) -> tuple[int, int]:
    terms = ref_terms(ref)
    key = _term_key(hyp)
    return sum(1 for t in terms if t in key), len(terms)


def metric_content(text: str) -> str:
    """cer_core 指标用的归一（去口癖、去标点、折叠口吃），照 2026-12-15 时护栏 content() 写的。
    这是指标的一部分，故意冻结、不追生产代码：改了它，新旧 cer_core 就不能比了。"""
    t = re.sub(r"就是说|我们说|怎么说呢|怎么说|对不对|对吧|应该说|就是那个|呃那个|其实呢|然后呢|这样子|什么的|好吧|的话|那个|这个|就是|然后|其实|那么|哎呀|嗯|呃|啊|哦|唉|诶|哎|呢|吧|嘛|啦|呀|哈", "", text.lower())
    t = "".join(c for c in t if c.isalnum())
    t = re.sub(r"[^\W_]{2,4}(?:不对|哦不|我是说|不是不是|说错了|重说)", "", t)
    chars = list(t)
    for n in range(12, 0, -1):
        if len(chars) < 2 * n:
            continue
        out, i = [], 0
        while i < len(chars):
            if i + 2 * n <= len(chars) and chars[i:i + n] == chars[i + n:i + 2 * n]:
                pat = chars[i:i + n]
                out.extend(pat)
                j = i + n
                while j + n <= len(chars) and chars[j:j + n] == pat:
                    j += n
                i = j
            else:
                out.append(chars[i]); i += 1
        chars = out
    for n in range(10, 3, -1):
        out, i = [], 0
        while i < len(chars):
            jumped = False
            if len(chars) - i >= 2 * n + 1 and sum(1 for c in chars[i:i + n] if ord(c) > 127) >= 3:
                for gap in range(1, 7):
                    if i + 2 * n + gap <= len(chars) and chars[i:i + n] == chars[i + n + gap:i + 2 * n + gap]:
                        i += n + gap
                        jumped = True
                        break
            if not jumped:
                out.append(chars[i]); i += 1
        chars = out
    return "".join(chars)


def cmd_score(bench_dir: Path, names: list[str]) -> None:
    """只读打分：不跑模型，用新指标重算已有结果文件。"""
    print(f"{'file':34s} {'set':6s} {'n':>4s} {'sim':>7s} {'cer_core':>9s} {'term_recall':>12s} {'fallback':>9s}")
    for name in names:
        path = bench_dir / name
        if not path.is_file():
            print(f"{name:34s} 缺失")
            continue
        rows = [json.loads(l) for l in path.read_text(encoding="utf-8").splitlines() if l.strip()]
        for label, keep in [("all", lambda r: True), ("long", lambda r: r.get("stratum") == "long"), ("short", lambda r: r.get("stratum") == "short")]:
            sub = [r for r in rows if keep(r) and (r.get("final") or r.get("raw_asr")) is not None]
            if not sub:
                continue
            sims, cers, hit, tot, fb = [], [], 0, 0, 0
            for r in sub:
                hyp = r.get("final", r.get("raw_asr", ""))
                ref = r["reference"]
                sims.append(sim_cov(hyp, ref)[0])
                cers.append(cer_core(hyp, ref))
                h, t = term_hits(hyp, ref)
                hit += h
                tot += t
                fb += 1 if r.get("used_fallback") else 0
            print(f"{name:34s} {label:6s} {len(sub):4d} {sum(sims)/len(sims)*100:6.2f}% {sum(cers)/len(cers)*100:8.2f}% "
                  f"{hit/max(1, tot)*100:7.2f}% ({hit}/{tot}) {fb:9d}")


# ------------------------------------------------------------------ 1. asr-bench（正式版代码）

def cmd_asr_bench(
    bench_dir: Path,
    out_name: str = "asr_prod.jsonl",
    model_path: Path | None = None,
    cuts: str | None = None,
    stratum: str | None = None,
    vocab: bool = False,
) -> None:
    if not VALLEY_EXE.is_file():
        raise SystemExit(f"找不到 {VALLEY_EXE}（先构建，或用 VALLEY_EXE 指定）")
    manifest = [json.loads(l) for l in (bench_dir / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    if stratum:
        manifest = [m for m in manifest if m.get("stratum") == stratum]
    wav_dir = bench_dir / "wav16k"
    wav_dir.mkdir(exist_ok=True)
    by_wav = {}
    for m in manifest:
        wav = wav_dir / f"{m['id']}.wav"
        if not wav.exists():
            to_wav(bench_dir / m["audio"], wav)
        by_wav[str(wav)] = m
    # 临时数据目录：本机词典快照（不带 API key）；换模型时写 asr_model
    run = bench_dir / "run-asr"
    shutil.rmtree(run, ignore_errors=True)
    run.mkdir()
    for name in DICT_FILES:
        if (DATA / name).exists():
            shutil.copy2(DATA / name, run / name)
    if model_path:
        (run / "config.json").write_text(json.dumps({"asr_model": str(model_path.resolve())}), encoding="utf-8")
    (run / "list.txt").write_text("\n".join(by_wav) + "\n", encoding="utf-8")
    out = run / "replay.jsonl"
    env = dict(os.environ, CARGO_BUILD_JOBS="2", VALLEY_GOLDEN_LIST=str(run / "list.txt"), VALLEY_GOLDEN_DICT=str(run),
               VALLEY_GOLDEN_OUT=str(out), VALLEY_REPLAY_EXE=str(VALLEY_EXE))
    if cuts:
        env["VALLEY_GOLDEN_CUTS"] = cuts
    if vocab:
        env["VALLEY_GOLDEN_VOCAB"] = "1"
    print(f"[asr-bench] {len(manifest)} 条，模型 {model_path.name if model_path else '默认'}，切段 {cuts or '35,40,46'}，词表偏置 {'Top-30+回声护栏' if vocab else '关'}，日志 {run / 'run.log'}", flush=True)
    t0 = time.perf_counter()
    with (run / "run.log").open("w", encoding="utf-8") as f:
        code = subprocess.run(["cargo", "test", "--release", "--lib", "golden_replay", "--", "--ignored", "--nocapture",
                               "--test-threads", "1"], cwd=TAURI, env=env, stdout=f, stderr=subprocess.STDOUT).returncode
    if code != 0:
        raise SystemExit(f"golden_replay 失败（退出码 {code}），见 {run / 'run.log'}")
    rows = []
    for g in (json.loads(l) for l in out.open(encoding="utf-8") if l.strip()):
        m = by_wav[g["wav"]]
        sim, cov = sim_cov(g["raw"], m["reference"])
        rows.append({**m, "raw_asr": g["raw"], "faithful": g["faithful"], "pieces": g["pieces"], "asr_ms": g["asr_ms"],
                     "tail_audio_ms": g.get("tail_audio_ms", 0),
                     "n_segs": g["segments"], "asr_ok": not g["error"], "asr_error": g["error"] or "",
                     "raw_sim": sim, "raw_cov": cov})
    (bench_dir / out_name).write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n", encoding="utf-8")
    print(f"[asr-bench] 用时 {time.perf_counter() - t0:.0f}s，写入 {bench_dir / out_name}", flush=True)
    _print_asr_summary(rows)


def _print_asr_summary(rows: list[dict]) -> None:
    for label, fn in [("ALL 200", lambda r: True), ("LONG 100", lambda r: r["stratum"] == "long"), ("SHORT 100", lambda r: r["stratum"] == "short")]:
        sub = [r for r in rows if fn(r) and r.get("asr_ok")]
        if not sub:
            continue
        print(f"  {label:9s}: sim={sum(r['raw_sim'] for r in sub)/len(sub)*100:.2f}% "
              f"cov={sum(r['raw_cov'] for r in sub)/len(sub)*100:.2f}% "
              f"avg_asr_ms={sum(r['asr_ms'] for r in sub)/len(sub):.0f}ms "
              f"avg_segs={sum(r.get('n_segs', 1) for r in sub)/len(sub):.2f}", flush=True)


# ------------------------------------------------------------------ 2. polish-bench（valley.exe --pipeline）

def cmd_polish_bench(bench_dir: Path, asr_name: str = "asr_prod.jsonl", out_name: str | None = None) -> None:
    """云端整理跑 bench_ls200，文字处理全部走 `valley.exe --pipeline`（和正式版同一份代码）。"""
    profile = "deep"
    rows = [json.loads(l) for l in (bench_dir / asr_name).read_text(encoding="utf-8").splitlines() if l.strip()]
    if not VALLEY_EXE.is_file():
        raise SystemExit(f"找不到 {VALLEY_EXE}（先构建，或用 VALLEY_EXE 指定）")
    proc = subprocess.Popen([str(VALLEY_EXE), "--pipeline", str(DATA)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, encoding="utf-8", creationflags=subprocess.CREATE_NO_WINDOW)
    assert proc.stdin and proc.stdout
    out_path = bench_dir / (out_name or f"polish_{profile}.jsonl")
    print(f"[{profile}] {len(rows)} 条走 valley.exe --pipeline ...", flush=True)
    results = []
    t_all = time.perf_counter()
    try:
        for i, row in enumerate(rows):
            # 新的 asr-bench 记了各段原文；旧结果文件只有拼好的 raw_asr，当一段
            req = {"segments": row["pieces"]} if row.get("pieces") else {"text": row["raw_asr"]}
            req["mode"] = "deep"
            t0 = time.perf_counter()
            proc.stdin.write(json.dumps(req, ensure_ascii=False) + "\n")
            proc.stdin.flush()
            r = json.loads(proc.stdout.readline())
            polish_ms = int((time.perf_counter() - t0) * 1000)
            draft = r["faithful"]
            final_text = r.get("deep", draft)
            reasons = list(r.get("loose", [])) + ([r["note"]] if r.get("used_fallback") and r.get("note") else [])
            verdict = diag.classify_pair(row["raw_asr"], draft, final_text, row["reference"], {"guard_reasons": reasons} if r.get("used_fallback") else {})
            results.append({
                "id": row["id"], "stratum": row["stratum"], "ms": row["ms"], "polish_ms": polish_ms,
                "raw": row["raw_asr"], "draft": draft, "final": final_text, "reference": row["reference"],
                "used_fallback": bool(r.get("used_fallback")), "guard_reasons": reasons,
                "terms": r.get("terms", []), "prompt_ver": r.get("prompt_ver"), "usage": r.get("usage"), "verdict": verdict,
                "paragraphs": final_text.count("\n\n") + 1, "ref_paragraphs": row["reference"].count("\n\n") + 1,
                "has_list": bool(re.search(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", final_text)),
                "ref_list": bool(re.search(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", row["reference"])),
            })
            if (i + 1) % 25 == 0 or i + 1 == len(rows):
                fbs = sum(1 for x in results if x["used_fallback"])
                print(f"  [{i+1:3d}/{len(rows)}] elapsed={time.perf_counter()-t_all:.1f}s fb={fbs}", flush=True)
    finally:
        proc.stdin.close()
        proc.wait(timeout=30)
    out_path.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in results) + "\n", encoding="utf-8")
    cost = sum((r.get("usage") or {}).get("cost_yuan") or 0 for r in results)
    print(f"Saved {out_path}（约 {cost:.3f} 元）", flush=True)
    if out_name is None:
        bls.cmd_report(bench_dir, [profile])
    cmd_score(bench_dir, [out_path.name])


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    ab = sub.add_parser("asr-bench")
    ab.add_argument("--out", default="asr_prod.jsonl")
    ab.add_argument("--model", type=Path, default=None, help="识别模型 gguf（默认正式版满血模型）")
    ab.add_argument("--cuts", default=None, help="切段秒数 seg,soft,hard（如 12,16,20，默认桌面 35,40,46）")
    ab.add_argument("--stratum", choices=["long", "short"], default=None, help="只跑 long 或 short 子集")
    ab.add_argument("--vocab", action="store_true", help="开启 Top-30 词表偏置 + 回声护栏（仅对支持 vocabulary 的模型生效）")
    pb_p = sub.add_parser("polish-bench")
    pb_p.add_argument("--asr", default="asr_prod.jsonl", help="输入的 ASR 结果文件")
    pb_p.add_argument("--out", default=None, help="输出文件名（默认 polish_deep.jsonl）")
    sc = sub.add_parser("score")
    sc.add_argument("files", nargs="*", default=["asr_v3_overlap.jsonl", "polish_cmp_full_cloud.jsonl"])
    args = p.parse_args()

    if args.cmd == "score":
        cmd_score(LS_DIR, args.files)
    elif args.cmd == "asr-bench":
        cmd_asr_bench(LS_DIR, args.out, args.model, args.cuts, args.stratum, args.vocab)
    elif args.cmd == "polish-bench":
        cmd_polish_bench(LS_DIR, asr_name=args.asr, out_name=args.out)


if __name__ == "__main__":
    main()
