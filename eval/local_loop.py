"""山谷 Valley 纯本地闭环评测、错音挖掘与 LoRA 数据集构建工具。

子命令（一次只跑一个重活，支持断点续跑）：
  1. asr-bench    : 用最新 Cohere 2.0 管线（Style::Clean + 40s/46s 切段 + prepare_for_asr）重跑 bench_ls200 全部 200 条
  2. polish-bench : 在 asr_v2_clean.jsonl 上跑 tidy-latest / deep-cb / tidy-rag（严格对齐最新 Rust 护栏与词典）
  3. mine-corpus  : 从 Typeless 历史里抽取 N 条（默认 1500，严格排除 bench_ls200）跑 Cohere 2.0 Clean，归档至 G:\\ValleyCorpus\\train1500
  4. build-memory : 从 train1500 自动挖掘高置信别名、语境错音记忆库（mistake_memory.json）与 Colab LoRA 训练集（valley_tidy_train.jsonl）
"""
from __future__ import annotations

import argparse
from collections import Counter, defaultdict
from contextlib import closing
import difflib
import json
import math
import os
from pathlib import Path
import random
import re
import sqlite3
import subprocess
import sys
import time
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "eval"))
import bench_long_short as bls  # noqa: E402
import diagnose_history as diag  # noqa: E402
import personal_bench as pb  # noqa: E402
from run_eval import spoken_numbers  # noqa: E402

DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
DB = DATA / "history.sqlite3"
TYPELESS_REC = Path(os.environ["APPDATA"]) / "Typeless.exe" / "Recordings"
LS_DIR = Path("G:/ValleyCorpus/bench_ls200")
TRAIN_DIR = Path("G:/ValleyCorpus/train1500")
NATIVE_DIR = ROOT / "runtime" / "transcribe.cpp" / "transcribe-native-windows-x86_64-cuda"
MODEL_PATH = ROOT / "runtime" / "transcribe.cpp" / "models" / "cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf"


def import_transcribe():
    sys.path.insert(0, str(ROOT / "runtime" / "transcribe.cpp"))
    os.add_dll_directory(str(NATIVE_DIR))
    os.environ["PATH"] = str(NATIVE_DIR) + os.pathsep + os.environ.get("PATH", "")
    os.environ["TRANSCRIBE_LIBRARY"] = str(NATIVE_DIR / "transcribe.dll")
    import transcribe_cpp as tc
    return tc


# ------------------------------------------------------------------ 最新音频管线（精确镜像 audio.rs）

def load_pcm_hp75(path: Path) -> np.ndarray:
    cmd = ["ffmpeg", "-v", "error", "-i", str(path), "-af", "highpass=f=75:poles=2", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"]
    raw = subprocess.check_output(cmd)
    return np.frombuffer(raw, dtype=np.float32).copy()


def soft_limit(arr: np.ndarray, knee: float = 0.82, headroom: float = 0.16) -> np.ndarray:
    a = np.abs(arr)
    mask = a > knee
    if not np.any(mask):
        return arr
    out = arr.copy()
    out[mask] = np.sign(arr[mask]) * (knee + headroom * np.tanh((a[mask] - knee) / headroom))
    return out


def prepare_for_asr(pcm_hp: np.ndarray) -> tuple[np.ndarray, float]:
    clean = pcm_hp.copy()
    frame = 320
    n_frames = len(clean) // frame
    gain_db = 0.0
    if n_frames > 0:
        frames = clean[:n_frames * frame].reshape(n_frames, frame)
        rms = np.sqrt(np.mean(frames * frames, axis=1))
        dbs = 20.0 * np.log10(np.maximum(rms, 1e-6))
        s = np.sort(dbs)
        floor_db = float(s[int(round((len(s) - 1) * 0.15))])
        idx = int(np.searchsorted(s, floor_db + 5.0, side="right"))
        if len(s) - idx < 3:
            idx = len(s) * 65 // 100
        active = s[idx:]
        speech_db = float(active[len(active) * 60 // 100])
        raw_need = max(0.0, min(28.0, -18.0 - speech_db))
        noise_cap = max(6.0, min(28.0, -34.0 - floor_db))
        gain_db = min(raw_need, noise_cap) if raw_need > 1.0 else 0.0
        if gain_db > 0.1:
            clean = soft_limit(clean * (10.0 ** (gain_db / 20.0)))
        elif float(np.max(np.abs(clean))) > 0.98:
            clean = soft_limit(clean)
    fade = min(128, len(clean) // 4)
    if fade > 0:
        ramp = np.linspace(0.0, 1.0, fade, dtype=np.float32)
        clean[:fade] *= ramp
        clean[-fade:] *= ramp[::-1]
    pad = np.zeros(2560, dtype=np.float32)
    return np.concatenate([pad, clean, pad]).astype(np.float32), gain_db


def split_latest_audio_rs(pcm: np.ndarray) -> list[np.ndarray]:
    """精确镜像最新 audio.rs::should_cut_frames（35s→460ms, >40s→240ms, >46s→160ms谷底）。"""
    frame = 320
    n_frames = len(pcm) // frame
    if n_frames <= 35 * 50:
        return [pcm]
    frames = pcm[:n_frames * frame].reshape(n_frames, frame)
    dbs = (20.0 * np.log10(np.maximum(np.sqrt(np.mean(frames * frames, axis=1)), 1e-6))).astype(np.float32)

    seg_frames = 35 * 50
    soft_cap = 40 * 50
    hard_cap = 46 * 50
    pause_long = 23
    pause_soft = 12
    valley_win = 8

    segs = []
    start_f = 0
    cur = seg_frames + 1
    while cur < len(dbs):
        sub = dbs[start_f:cur]
        n = len(sub)
        if n > seg_frames:
            s = np.sort(sub[n - seg_frames:])
            voice = float(s[seg_frames * 9 // 10])
            floor = float(s[seg_frames // 10])
            if voice - floor < 6.0:
                floor = float(s[pause_long - 1])
            if not (voice - floor < 6.0 and voice > -80.0):
                thr = max(-80.0, floor + min(5.0, (voice - floor) * 0.25))
                need = pause_soft if n > soft_cap else pause_long
                win_start = n - 500
                end = n
                cut_rel = None
                for i in range(n - 1, win_start - 1, -1):
                    if sub[i] > thr:
                        end = i
                    elif end - i >= need:
                        st = win_start
                        for j in range(i - 1, win_start - 1, -1):
                            if sub[j] > thr:
                                st = j + 1
                                break
                        cut_rel = (st + end) // 2
                        break
                if cut_rel is None and n > hard_cap:
                    win = sub[win_start:n]
                    cs = np.cumsum(np.insert(win, 0, 0.0))
                    avg = (cs[valley_win:] - cs[:-valley_win]) / valley_win
                    cut_rel = win_start + int(np.argmin(avg)) + valley_win // 2
                if cut_rel is not None:
                    cut_abs = start_f + cut_rel
                    segs.append(pcm[start_f * frame:cut_abs * frame])
                    start_f = cut_abs
                    cur = start_f + seg_frames + 1
                    continue
        cur += 10
    if start_f * frame < len(pcm):
        segs.append(pcm[start_f * frame:])
    return segs


OVERLAP_SAMPLES = 60 * 320  # audio.rs::OVERLAP_FRAMES：后一段多带前一段末尾 1.2 秒


def drop_overlap(prev: str, nxt: str) -> str:
    """镜像 text.rs::drop_overlap（同样的测试样例见 text.rs overlap_tests）。"""
    tail_n, head_start, head_n, min_run = 10, 6, 40, 3
    tail = [c.lower() for c in prev if c.isalnum()]
    tail = tail[max(0, len(tail) - (tail_n + head_n)):]
    head = [(i + 1, c.lower()) for i, c in enumerate(nxt) if c.isalnum()][:head_n]
    best = None
    for start in range(min(len(head), head_start)):
        for t0 in range(len(tail)):
            run = 0
            while start + run < len(head) and t0 + run < len(tail) and head[start + run][1] == tail[t0 + run]:
                run += 1
            if run >= min_run and t0 + run + tail_n >= len(tail) and (best is None or run > best[0]):
                best = (run, start + run - 1)
    if best is None:
        return nxt
    return nxt[head[best[1]][0]:].lstrip("".join(c for c in set(nxt) if not c.isalnum()))


def transcribe_like_app(sess, pcm: np.ndarray) -> tuple[str, float, float, int]:
    """和 lib.rs 一样：按 audio.rs 切段，后段带 1.2 秒重叠，拼接时去重。返回 (原文, 总耗时, 尾段耗时, 段数)。"""
    cuts = split_latest_audio_rs(pcm)
    parts: list[str] = []
    last_raw = ""
    total_ms = tail_ms = 0.0
    pos = 0
    for i, seg in enumerate(cuts):
        lead = min(OVERLAP_SAMPLES, pos) if i > 0 else 0
        audio = pcm[pos - lead: pos + len(seg)]
        pos += len(seg)
        arr, _ = prepare_for_asr(audio)
        t0 = time.perf_counter()
        res = sess.run(arr, language="zh", timestamps="none", transcript_style="clean")
        tail_ms = (time.perf_counter() - t0) * 1000.0
        total_ms += tail_ms
        full = collapse_asr_loops(res.text.strip())
        text = drop_overlap(last_raw, full) if lead else full
        last_raw = full
        if text:
            parts.append(text)
    return "".join(parts), total_ms, tail_ms, len(cuts)


def collapse_asr_loops(text: str) -> str:
    # 轻量镜像 engine.rs::collapse_asr_loops
    s = text
    for p in range(24, 1, -1):
        s = re.sub(rf"(.{{{p}}})\1{{2,}}", r"\1", s)
    return s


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
    return rust_content_fixed(spoken_numbers(text))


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
        terms = {e["term"] for e in json.loads((data / "typeless-dictionary.json").read_text(encoding="utf-8"))["entries"]}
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


# ------------------------------------------------------------------ 1. asr-bench (200条最新管线)

def cmd_asr_bench(bench_dir: Path, out_name: str = "asr_v2_clean.jsonl") -> None:
    manifest = [json.loads(l) for l in (bench_dir / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    out_path = bench_dir / out_name
    done: dict[str, dict] = {}
    if out_path.is_file():
        for l in out_path.read_text(encoding="utf-8").splitlines():
            if l.strip():
                r = json.loads(l)
                if r.get("asr_ok"):
                    done[r["id"]] = r
    todo = [m for m in manifest if m["id"] not in done]
    print(f"[asr-bench] total={len(manifest)} cached={len(done)} todo={len(todo)}", flush=True)
    if not todo:
        _print_asr_summary(list(done.values()))
        return

    tc = import_transcribe()
    t_all = time.perf_counter()
    with tc.Model(str(MODEL_PATH), backend="cuda") as model:
        with model.session(n_threads=2) as sess:
            sess.run(np.zeros(16000, dtype=np.float32), language="zh", timestamps="none", transcript_style="clean")
            for idx, m in enumerate(todo, 1):
                ap = bench_dir / m["audio"]
                try:
                    pcm = load_pcm_hp75(ap)
                    raw_asr, total_ms, tail_ms, n_segs = transcribe_like_app(sess, pcm)
                    sim, cov = sim_cov(raw_asr, m["reference"])
                    done[m["id"]] = {
                        **m,
                        "raw_asr": raw_asr,
                        "asr_ms": round(total_ms),
                        "tail_asr_ms": round(tail_ms),
                        "n_segs": n_segs,
                        "asr_ok": True,
                        "asr_error": "",
                        "raw_sim": sim,
                        "raw_cov": cov,
                    }
                except Exception as exc:
                    done[m["id"]] = {**m, "raw_asr": "", "asr_ms": 0, "tail_asr_ms": 0, "n_segs": 0, "asr_ok": False, "asr_error": str(exc), "raw_sim": 0.0, "raw_cov": 0.0}
                if idx % 25 == 0 or idx == len(todo):
                    ordered = [done[x["id"]] for x in manifest if x["id"] in done]
                    out_path.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in ordered) + "\n", encoding="utf-8")
                    avg_s = sum(r["raw_sim"] for r in ordered) / max(1, len(ordered))
                    avg_c = sum(r["raw_cov"] for r in ordered) / max(1, len(ordered))
                    print(f"  [{len(ordered):3d}/{len(manifest)}] elapsed={time.perf_counter()-t_all:.1f}s raw_sim={avg_s*100:.2f}% raw_cov={avg_c*100:.2f}%", flush=True)

    ordered = [done[x["id"]] for x in manifest if x["id"] in done]
    _print_asr_summary(ordered)


def _print_asr_summary(rows: list[dict]) -> None:
    for label, fn in [("ALL 200", lambda r: True), ("LONG 100", lambda r: r["stratum"] == "long"), ("SHORT 100", lambda r: r["stratum"] == "short")]:
        sub = [r for r in rows if fn(r) and r.get("asr_ok")]
        if not sub:
            continue
        print(
            f"  {label:9s}: sim={sum(r['raw_sim'] for r in sub)/len(sub)*100:.2f}% "
            f"cov={sum(r['raw_cov'] for r in sub)/len(sub)*100:.2f}% "
            f"avg_tail_ms={sum(r.get('tail_asr_ms', r['asr_ms']) for r in sub)/len(sub):.0f}ms "
            f"avg_segs={sum(r.get('n_segs', 1) for r in sub)/len(sub):.2f}",
            flush=True,
        )


# ------------------------------------------------------------------ 2. polish-bench（镜像最新 Rust 护栏 + 可选本地动态错音记忆 RAG）

def extract_rust_const(name: str) -> str:
    src = (ROOT / "app" / "src-tauri" / "src" / "polish.rs").read_text(encoding="utf-8")
    m = re.search(rf'const {name}: &str = "((?:[^"\\]|\\.)*)";', src)
    assert m, f"const {name} not found in polish.rs"
    return json.loads('"' + m.group(1) + '"')


def rust_content_fixed(text: str) -> str:
    """精确镜像最新 polish.rs::content（含修复后的 >=3 非 ASCII 汉字重起句折叠）。"""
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


VALLEY_EXE = Path(os.environ.get("VALLEY_EXE", r"G:\build_cache\cargo-target\release\valley.exe"))


class RustGuard:
    """生产护栏：`valley.exe --guard` 常驻子进程，一行进一行出。"""

    def __init__(self) -> None:
        if not VALLEY_EXE.is_file():
            raise SystemExit(f"找不到 {VALLEY_EXE}（先构建，或用 VALLEY_EXE 指定）")
        self.proc = subprocess.Popen([str(VALLEY_EXE), "--guard"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     text=True, encoding="utf-8")

    def check(self, src: str, out: str, dictionary: list[str], allowed: list[str]) -> tuple[list[str], str]:
        assert self.proc.stdin and self.proc.stdout
        self.proc.stdin.write(json.dumps({"src": src, "out": out, "dict": list(dictionary), "allowed": list(allowed)}, ensure_ascii=False) + "\n")
        self.proc.stdin.flush()
        resp = json.loads(self.proc.stdout.readline())
        return resp["reasons"], resp["final"]

    def close(self) -> None:
        if self.proc.stdin:
            self.proc.stdin.close()
        self.proc.wait(timeout=5)


def guard_deep_cb(src: str, raw_resp: str, out: str) -> list[str]:
    reasons = []
    t = out.strip()
    if not t:
        return ["输出为空"]
    if src.strip() == t:
        return []
    for tag in ("<input>", "</input>", "<terms>", "</terms>", "<output>", "<think>", "</think>"):
        if tag in t:
            reasons.append(f"泄漏标签 {tag}")
            break
    if "<output>" not in raw_resp:
        low, slow = t.lower(), src.strip().lower()
        for p in ("抱歉，我无法", "抱歉,我无法", "对不起，我无法", "对不起,我无法", "作为一个ai", "作为一个人工智能", "好的，以下是", "好的,以下是", "以下是整理", "以下是润色", "以下是为您"):
            if low.startswith(p) and not slow.startswith(p):
                reasons.append("越界助手回复")
                break
    sn = sum(1 for c in src if c.isalnum())
    on = sum(1 for c in t if c.isalnum())
    if sn >= 60 and on < 12 and on < sn * 0.15:
        reasons.append(f"极端截断 {sn}->{on}")
    elif sn >= 6 and on > sn * 1.65 + 24:
        reasons.append(f"失控膨胀 {sn}->{on}")
    p_ns = re.sub(r"\s+", "", t)
    s_ns = re.sub(r"\s+", "", src)
    if len(p_ns) >= 40:
        m = re.search(r"(.{10,40})\1{3,}", p_ns)
        if m and m.group(0) not in s_ns:
            reasons.append("输出复读循环")
    return reasons


def _contains_trigger(text_low: str, needle_low: str) -> bool:
    if not needle_low:
        return False
    if all(ord(c) < 128 and (c.isalnum() or c in " -") for c in needle_low):
        return bool(re.search(rf"(?<![a-z0-9]){re.escape(needle_low)}(?![a-z0-9])", text_low))
    return needle_low in text_low


def retrieve_rag_hints(chunk: str, memory: list[dict], max_pairs: int = 4) -> list[str]:
    low = chunk.lower()
    hits = []
    for item in memory:
        w = item["wrong"]
        r = item["right"]
        if _contains_trigger(low, w.lower()) and not _contains_trigger(low, r.lower()):
            hits.append(f"{w}→{r}")
            if len(hits) >= max_pairs:
                break
    return hits


def cmd_polish_bench(bench_dir: Path, profile: str, memory_path: Path | None, lora_path: Path | None = None, lora_scale: float = 1.0, asr_name: str = "asr_v2_clean.jsonl", out_name: str | None = None) -> None:
    asr_path = bench_dir / asr_name
    rows = [json.loads(l) for l in asr_path.read_text(encoding="utf-8").splitlines() if l.strip()]
    rules = pb.load_alias_rules()
    memory = json.loads(memory_path.read_text(encoding="utf-8"))["confusions"] if (memory_path and memory_path.is_file()) else []
    use_api = profile.startswith("deep")
    cfg = json.loads((DATA / "config.json").read_text(encoding="utf-8")) if use_api else {}

    if use_api:
        sys_p = extract_rust_const("DEEP_SYSTEM")
        shots = [(extract_rust_const(f"DEEP_EX{i}_U"), extract_rust_const(f"DEEP_EX{i}_A")) for i in (1, 2, 3)]
        chunk_chars = 1600
    else:
        sys_p = extract_rust_const("TIDY_SYSTEM")
        shots = []  # 生产 2026-12-15 起 0-shot（LoRA v2），示例常量已从 polish.rs 删除
        chunk_chars = 420  # 与 polish.rs::run_tidy 一致

    base_msgs = [{"role": "system", "content": sys_p}]
    for u, a in shots:
        base_msgs.append({"role": "user", "content": u})
        base_msgs.append({"role": "assistant", "content": a})

    port = 0
    proc = None
    rust_guard = None if use_api else RustGuard()
    if not use_api:
        port = pb.pick_free_port()
        print(f"[{profile}] starting llama-server on port {port} ({len(rows)} clips, rag={len(memory)} pairs, shots={len(shots)}, lora={lora_path}, scale={lora_scale:.2f})...", flush=True)
        proc = pb.start_llama(port, lora_path=lora_path, lora_scale=lora_scale)
        try:
            pb.call_llama(port, base_msgs + [{"role": "user", "content": "<input>好的</input>"}], 4)
        except Exception:
            pass
    else:
        print(f"[{profile}] calling DeepSeek API ({len(rows)} clips)...", flush=True)

    out_path = bench_dir / (out_name or f"polish_{profile}.jsonl")
    vocab = None
    if os.environ.get("VALLEY_VOCAB_HINTS") == "1":
        import vocab_hints
        held = {json.loads(l)["id"] for l in (bench_dir / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()}
        vocab = vocab_hints.load_vocab(held)  # 评测集 200 条不进词表
        print(f"[{profile}] vocab hints on ({len(vocab.by_key)} 拼音键)", flush=True)
    try:
        results = []
        t_all = time.perf_counter()
        for i, row in enumerate(rows):
            raw = row["raw_asr"]
            draft, hits = pb.apply_dict(pb.normalize_text(raw), rules)
            terms = list(hits)
            for t in bls.extra_context_terms(draft):
                if t not in terms:
                    terms.append(t)
            chunks = pb.split_chunks(draft, chunk_chars)
            out_parts = []
            fallbacks = 0
            all_reasons = []
            rag_triggered = 0
            t0 = time.perf_counter()
            for ch in chunks:
                if not ch.strip():
                    continue
                ch_terms = list(terms[:12])
                if memory:
                    rag = retrieve_rag_hints(ch, memory, max_pairs=5)
                    if rag:
                        rag_triggered += 1
                        for pair in rag:
                            if pair not in ch_terms:
                                ch_terms.append(pair)
                if vocab is not None:
                    # 第①层：个人用词表的同音误听提示排最前，保证落在护栏认的前 12 个里
                    pairs = [f"{w}→{r}" for w, r, _ in vocab.hints(ch, limit=4)]
                    ch_terms = pairs + [t for t in ch_terms if t not in pairs]
                user_msg = f"<terms>{', '.join(ch_terms[:15])}</terms>\n<input>{ch}</input>" if ch_terms else f"<input>{ch}</input>"
                try:
                    if use_api:
                        pol = pb.call_remote_api(cfg, base_msgs + [{"role": "user", "content": user_msg}])
                        reasons = guard_deep_cb(ch, f"<output>{pol}</output>", pol)
                    else:
                        pol = pb.call_llama(port, base_msgs + [{"role": "user", "content": user_msg}], max(64, len(ch) * 2 + 24))
                        # 生产护栏原样判定；退回时同样投影标点（与 polish.rs::run_tidy 一致）
                        reasons, pol = rust_guard.check(ch, pol, hits, ch_terms[:12])
                    if reasons:
                        fallbacks += 1
                        all_reasons.extend(reasons)
                        out_parts.append(pol if not use_api else ch)
                    else:
                        out_parts.append(pol)
                except Exception as exc:
                    fallbacks += 1
                    all_reasons.append(str(exc))
                    out_parts.append(ch)
            polish_ms = int((time.perf_counter() - t0) * 1000)
            final_text = "".join(out_parts)
            verdict = diag.classify_pair(raw, draft, final_text, row["reference"], {"guard_reasons": all_reasons} if fallbacks else {})
            results.append({
                "id": row["id"], "stratum": row["stratum"], "ms": row["ms"], "polish_ms": polish_ms,
                "raw": raw, "draft": draft, "final": final_text, "reference": row["reference"],
                "used_fallback": fallbacks > 0, "guard_reasons": all_reasons, "verdict": verdict,
                "paragraphs": final_text.count("\n\n") + 1, "ref_paragraphs": row["reference"].count("\n\n") + 1,
                "has_list": bool(re.search(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", final_text)),
                "ref_list": bool(re.search(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", row["reference"])),
                "rag_hits": rag_triggered,
            })
            if (i + 1) % 25 == 0 or i + 1 == len(rows):
                avg_s = sum(x["verdict"]["similarity"] for x in results) / len(results)
                avg_c = sum(x["verdict"]["ref_coverage"] for x in results) / len(results)
                drifts = sum(1 for x in results if x["verdict"]["tag"] == "polish_drift")
                fbs = sum(1 for x in results if x["used_fallback"])
                print(f"  [{i+1:3d}/{len(rows)}] elapsed={time.perf_counter()-t_all:.1f}s sim={avg_s*100:.1f}% cov={avg_c*100:.1f}% drifts={drifts} fb={fbs}", flush=True)
        out_path.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in results) + "\n", encoding="utf-8")
        print(f"Saved {out_path}", flush=True)
        if out_name is None:
            bls.cmd_report(bench_dir, [profile])
        cmd_score(bench_dir, [out_path.name])
    finally:
        if rust_guard is not None:
            rust_guard.close()
        if proc is not None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()


# ------------------------------------------------------------------ 3. mine-corpus（1500条训练集，严格排除 bench_ls200）

def cmd_mine_corpus(out_dir: Path, n_total: int, seed: int) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)
    # 严格排除 bench_ls200 全部 200 条，防测试集泄漏！
    held_out = {json.loads(l)["id"] for l in (LS_DIR / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()}
    manifest_path = out_dir / "manifest.jsonl"

    if manifest_path.is_file():
        manifest = [json.loads(l) for l in manifest_path.read_text(encoding="utf-8").splitlines() if l.strip()]
    else:
        rng = random.Random(seed)
        with closing(sqlite3.connect(DB.resolve().as_uri() + "?mode=ro", uri=True)) as db:
            db.row_factory = sqlite3.Row
            rows = db.execute(
                """SELECT id, started, ms, body FROM entries
                   WHERE source='typeless' AND kind='voice_transcript'
                     AND has_audio=1 AND length(trim(body)) >= 8
                   ORDER BY started DESC"""
            ).fetchall()
        long_pool, mid_pool, short_pool = [], [], []
        for r in rows:
            if r["id"] in held_out:
                continue
            ogg = TYPELESS_REC / f"{r['id']}.ogg"
            if not (ogg.is_file() and ogg.stat().st_size > 1200):
                continue
            chars = len(re.sub(r"\s+", "", r["body"]))
            item = {"id": r["id"], "started": r["started"], "ms": r["ms"], "reference": r["body"], "audio": str(ogg)}
            if 25000 <= r["ms"] <= 120000 and chars >= 45:
                long_pool.append(item)
            elif 12000 <= r["ms"] < 25000 and chars >= 20:
                mid_pool.append(item)
            elif 3000 <= r["ms"] < 12000 and chars >= 8:
                short_pool.append(item)

        def pick_valid(pool: list[dict], target: int, recent_frac: float = 0.6) -> list[dict]:
            cut = min(len(pool), max(target, int(len(pool) * 0.45)))
            recent, older = list(pool[:cut]), list(pool[cut:])
            rng.shuffle(recent); rng.shuffle(older)
            want_recent = int(target * recent_frac)
            res = []
            for src, cap in ((recent, want_recent), (older, target), (recent, target)):
                for x in src:
                    if len(res) >= cap:
                        break
                    if any(y["id"] == x["id"] for y in res):
                        continue
                    if bls.is_valid_ogg(Path(x["audio"])):
                        res.append(x)
            return res[:target]

        print(f"[mine-corpus] pools: long={len(long_pool)} mid={len(mid_pool)} short={len(short_pool)}", flush=True)
        n_long = int(n_total * 0.45)
        n_mid = int(n_total * 0.30)
        n_short = n_total - n_long - n_mid
        picked = (
            [{**x, "stratum": "long"} for x in pick_valid(long_pool, n_long)]
            + [{**x, "stratum": "mid"} for x in pick_valid(mid_pool, n_mid)]
            + [{**x, "stratum": "short"} for x in pick_valid(short_pool, n_short)]
        )
        assert not any(x["id"] in held_out for x in picked), "LEAK!"
        manifest = [{**x, "idx": i} for i, x in enumerate(picked)]
        manifest_path.write_text("\n".join(json.dumps(x, ensure_ascii=False) for x in manifest) + "\n", encoding="utf-8")
        print(f"[mine-corpus] built disjoint manifest={len(manifest)} (long={n_long}, mid={n_mid}, short={n_short}, held_out_overlap=0)", flush=True)

    out_path = out_dir / "asr_clean.jsonl"
    done: dict[str, dict] = {}
    if out_path.is_file():
        for l in out_path.read_text(encoding="utf-8").splitlines():
            if l.strip():
                r = json.loads(l)
                if r.get("asr_ok"):
                    done[r["id"]] = r
    todo = [m for m in manifest if m["id"] not in done]
    print(f"[mine-corpus] total={len(manifest)} cached={len(done)} todo={len(todo)}", flush=True)
    if not todo:
        return

    tc = import_transcribe()
    t_all = time.perf_counter()
    with tc.Model(str(MODEL_PATH), backend="cuda") as model:
        with model.session(n_threads=2) as sess:
            sess.run(np.zeros(16000, dtype=np.float32), language="zh", timestamps="none", transcript_style="clean")
            for idx, m in enumerate(todo, 1):
                try:
                    pcm = load_pcm_hp75(Path(m["audio"]))
                    raw_asr, total_ms, _, n_segs = transcribe_like_app(sess, pcm)
                    sim, cov = sim_cov(raw_asr, m["reference"])
                    done[m["id"]] = {**m, "raw_asr": raw_asr, "asr_ms": round(total_ms), "n_segs": n_segs, "asr_ok": True, "raw_sim": sim, "raw_cov": cov}
                except Exception as exc:
                    done[m["id"]] = {**m, "raw_asr": "", "asr_ms": 0, "n_segs": 0, "asr_ok": False, "asr_error": str(exc), "raw_sim": 0.0, "raw_cov": 0.0}
                if idx % 50 == 0 or idx == len(todo):
                    ordered = [done[x["id"]] for x in manifest if x["id"] in done]
                    out_path.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in ordered) + "\n", encoding="utf-8")
                    avg_s = sum(r["raw_sim"] for r in ordered if r.get("asr_ok")) / max(1, sum(1 for r in ordered if r.get("asr_ok")))
                    print(f"  [{len(ordered):4d}/{len(manifest)}] elapsed={time.perf_counter()-t_all:.1f}s avg_sim={avg_s*100:.2f}%", flush=True)


# ------------------------------------------------------------------ 4. build-memory + Colab LoRA 数据集

def _is_cn_num_or_filler(s: str) -> bool:
    if re.fullmatch(r"[零一二两三四五六七八九十百千万亿点0-9.%]+", s):
        return True
    if re.fullmatch(r"[的得地了着过呢吧嘛呀啊哦嗯呃哈就也都很再还这那个我你他她它吗么呀]+", s):
        return True
    return False


def _tokenize_mixed(text: str) -> list[str]:
    """把文本切分为：单个汉字 或 完整英文/数字词（避免英文单词被拆成 hy->pb 碎片）。"""
    return re.findall(r"[A-Za-z][A-Za-z0-9._+-]*|[0-9]+(?:\.[0-9]+)*|[\u4e00-\u9fff]", text)


def cmd_build_memory(train_dir: Path) -> None:
    asr_path = train_dir / "asr_clean.jsonl"
    rows = [json.loads(l) for l in asr_path.read_text(encoding="utf-8").splitlines() if l.strip()]
    ok_rows = [r for r in rows if r.get("asr_ok") and r.get("raw_asr")]
    rules = pb.load_alias_rules()

    sub_counts: Counter[tuple[str, str]] = Counter()
    sub_orig_right: dict[tuple[str, str], Counter[str]] = defaultdict(Counter)
    sub_examples: dict[tuple[str, str], list[str]] = defaultdict(list)

    all_drafts = []
    for r in ok_rows:
        draft, hits = pb.apply_dict(pb.normalize_text(r["raw_asr"]), rules)
        ref = r["reference"]
        all_drafts.append((r, draft, hits))
        ta_orig = _tokenize_mixed(draft)
        tb_orig = _tokenize_mixed(ref)
        ta = [x.lower() for x in ta_orig]
        tb = [x.lower() for x in tb_orig]
        m = difflib.SequenceMatcher(None, ta, tb)
        ops = m.get_opcodes()
        for oi, (tag, i1, i2, j1, j2) in enumerate(ops):
            if tag != "replace":
                continue
            la, lb = i2 - i1, j2 - j1
            # 情形 1：整词英文/混合词替换（1..3 token -> 1..3 token，其中含拉丁词）
            sa_toks, sb_toks = ta[i1:i2], tb[j1:j2]
            sb_raw_toks = tb_orig[j1:j2]
            has_lat = any(x[0].isascii() and x[0].isalpha() for x in sa_toks + sb_toks)
            if has_lat and 1 <= la <= 3 and 1 <= lb <= 3:
                sa_s = " ".join(sa_toks) if all(x.isascii() for x in sa_toks) else "".join(sa_toks)
                sb_s = " ".join(sb_toks) if all(x.isascii() for x in sb_toks) else "".join(sb_toks)
                sb_raw = " ".join(sb_raw_toks) if all(x.isascii() for x in sb_raw_toks) else "".join(sb_raw_toks)
                if sa_s != sb_s and len(sa_s) >= 2 and len(sb_s) >= 2 and not _is_cn_num_or_filler(sa_s):
                    sub_counts[(sa_s, sb_s)] += 1
                    sub_orig_right[(sa_s, sb_s)][sb_raw] += 1
                    if len(sub_examples[(sa_s, sb_s)]) < 2:
                        ctx_a = "".join(ta_orig[max(0, i1-4):min(len(ta_orig), i2+4)])
                        ctx_b = "".join(tb_orig[max(0, j1-4):min(len(tb_orig), j2+4)])
                        sub_examples[(sa_s, sb_s)].append(f"{ctx_a} => {ctx_b}")
                continue

            # 情形 2：2~4 字中文词替换（如 护栏↔互联、排版↔白板、口述↔扣数、制度↔只读）
            if not has_lat and 2 <= la <= 4 and 2 <= lb <= 4 and abs(la - lb) <= 1:
                sa_s = "".join(sa_toks)
                sb_s = "".join(sb_toks)
                if sa_s != sb_s and not _is_cn_num_or_filler(sa_s) and not _is_cn_num_or_filler(sb_s):
                    sub_counts[(sa_s, sb_s)] += 1
                    sub_orig_right[(sa_s, sb_s)][sb_s] += 1
                    if len(sub_examples[(sa_s, sb_s)]) < 2:
                        ctx_a = "".join(ta_orig[max(0, i1-4):min(len(ta_orig), i2+4)])
                        ctx_b = "".join(tb_orig[max(0, j1-4):min(len(tb_orig), j2+4)])
                        sub_examples[(sa_s, sb_s)].append(f"{ctx_a} => {ctx_b}")
                continue

            # 情形 3：单字中文同音替换（如 视频→音频、本机→本地、换期→换气、绘画→会话、复合→复核）
            # 向左或向右各扩 1 个公共汉字构成 2 字实词（跳过虚词/数字）
            if not has_lat and la == 1 and lb == 1:
                ca, cb = sa_toks[0], sb_toks[0]
                if ca == cb or _is_cn_num_or_filler(ca) or _is_cn_num_or_filler(cb):
                    continue
                # 优先检查左邻/右邻是否紧接 equal 汉字
                expanded = []
                if i1 > 0 and j1 > 0 and ta[i1 - 1] == tb[j1 - 1] and "\u4e00" <= ta[i1 - 1] <= "\u9fff" and not _is_cn_num_or_filler(ta[i1 - 1]):
                    expanded.append((ta[i1 - 1] + ca, tb[j1 - 1] + cb))
                if i2 < len(ta) and j2 < len(tb) and ta[i2] == tb[j2] and "\u4e00" <= ta[i2] <= "\u9fff" and not _is_cn_num_or_filler(ta[i2]):
                    expanded.append((ca + ta[i2], cb + tb[j2]))
                for sa_s, sb_s in expanded:
                    if not _is_cn_num_or_filler(sa_s) and not _is_cn_num_or_filler(sb_s):
                        sub_counts[(sa_s, sb_s)] += 1
                        sub_orig_right[(sa_s, sb_s)][sb_s] += 1
                        if len(sub_examples[(sa_s, sb_s)]) < 2:
                            ctx_a = "".join(ta_orig[max(0, i1-4):min(len(ta_orig), i2+4)])
                            ctx_b = "".join(tb_orig[max(0, j1-4):min(len(tb_orig), j2+4)])
                            sub_examples[(sa_s, sb_s)].append(f"{ctx_a} => {ctx_b}")

    # 统计候选 wrong 词在正确文稿里原样出现的次数（区分无歧义必错 vs 语境敏感）
    cand_wrongs = {w for (w, _), c in sub_counts.items() if c >= 2}
    ref_keep_cnt: Counter[str] = Counter()
    for r, _, _ in all_drafts:
        ref_low = r["reference"].lower()
        for w in cand_wrongs:
            if w in ref_low:
                ref_keep_cnt[w] += 1

    best_by_wrong: dict[str, tuple[str, str, int]] = {}
    for (w, rt_low), c in sub_counts.most_common():
        if c < 2:
            continue
        if w not in best_by_wrong:
            rt_canon = sub_orig_right[(w, rt_low)].most_common(1)[0][0]
            best_by_wrong[w] = (rt_low, rt_canon, c)

    unambiguous = []
    confusions = []
    for w, (rt_low, rt_canon, c) in sorted(best_by_wrong.items(), key=lambda kv: -kv[1][2]):
        kept = ref_keep_cnt[w]
        precision = c / max(1, c + kept)
        # 过滤无意义极短英文单字母误匹配或纯大小写差异
        if w.lower() == rt_canon.lower():
            continue
        rec = {
            "wrong": w,
            "right": rt_canon,
            "count": c,
            "kept_in_ref": kept,
            "precision": round(precision, 3),
            "examples": sub_examples[(w, rt_low)],
        }
        if precision >= 0.85 and c >= 3 and len(w) >= 2:
            unambiguous.append(rec)
        if (c >= 3 and precision >= 0.15) or (c >= 2 and precision >= 0.50):
            confusions.append(rec)

    mem_path = train_dir / "mistake_memory.json"
    mem_path.write_text(json.dumps({
        "source_clips": len(ok_rows),
        "unambiguous_aliases": unambiguous[:120],
        "confusions": confusions[:250],
    }, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"[build-memory] clips={len(ok_rows)} unambiguous={len(unambiguous)} confusions={len(confusions)} -> {mem_path}")
    print("  Top 25 unambiguous aliases:")
    for x in unambiguous[:25]:
        print(f"    {x['count']:3d} (prec={x['precision']:.2f}) {x['wrong']} -> {x['right']}")
    print("  Top 35 context confusions:")
    for x in confusions[:35]:
        print(f"    {x['count']:3d} (kept={x['kept_in_ref']:3d}, prec={x['precision']:.2f}) {x['wrong']} -> {x['right']}")

    # 同步导出 Colab QLoRA 忠实纠错 SFT 训练集
    sys_p = extract_rust_const("TIDY_SYSTEM")
    train_lines = []
    for r, draft, hits in all_drafts:
        ref = r["reference"].strip()
        if not draft.strip() or not ref:
            continue
        sim, cov = sim_cov(draft, ref)
        lr = len(norm_cmp(ref)) / max(1, len(norm_cmp(draft)))
        if sim < 0.62 or lr < 0.60 or lr > 1.25:
            continue
        tidy_target = re.sub(r"\n{2,}", " ", ref)
        tidy_target = re.sub(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", "", tidy_target).strip()
        tidy_target = re.sub(r"\s{2,}", " ", tidy_target)
        if len(draft) > 480 or len(tidy_target) > 480:
            continue
        terms = list(hits)
        for t in bls.extra_context_terms(draft):
            if t not in terms:
                terms.append(t)
        rag = retrieve_rag_hints(draft, confusions[:200], max_pairs=4)
        for pair in rag:
            if pair not in terms:
                terms.append(pair)
        user_msg = f"<terms>{', '.join(terms[:15])}</terms>\n<input>{draft}</input>" if terms else f"<input>{draft}</input>"
        train_lines.append(json.dumps({
            "id": r["id"],
            "sim": round(sim, 3),
            "messages": [
                {"role": "system", "content": sys_p},
                {"role": "user", "content": user_msg},
                {"role": "assistant", "content": f"<output>{tidy_target}</output>"},
            ],
        }, ensure_ascii=False))

    sft_path = train_dir / "valley_tidy_train.jsonl"
    sft_path.write_text("\n".join(train_lines) + "\n", encoding="utf-8")
    print(f"[build-memory] exported {len(train_lines)} clean SFT pairs -> {sft_path}")


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    ab = sub.add_parser("asr-bench")
    ab.add_argument("--out", default="asr_v2_clean.jsonl")
    pb_p = sub.add_parser("polish-bench")
    pb_p.add_argument("--profile", choices=["tidy-latest", "deep-cb", "tidy-rag", "tidy-lora-rag", "tidy-lora-0shot", "tidy-lora-s040"], required=True)
    pb_p.add_argument("--memory", type=Path, default=TRAIN_DIR / "mistake_memory.json")
    pb_p.add_argument("--lora", type=Path, default=ROOT / "runtime" / "polish" / "valley-tidy-lora.gguf")
    pb_p.add_argument("--lora-scale", type=float, default=None)
    pb_p.add_argument("--asr", default="asr_v2_clean.jsonl", help="输入的 ASR 结果文件")
    pb_p.add_argument("--out", default=None, help="输出文件名（默认 polish_<profile>.jsonl）")
    mc = sub.add_parser("mine-corpus")
    mc.add_argument("--n", type=int, default=1500)
    mc.add_argument("--seed", type=int, default=202612)
    mc.add_argument("--out-dir", type=Path, default=TRAIN_DIR, help="语料目录（有 manifest 就续跑）")
    sub.add_parser("build-memory")
    sc = sub.add_parser("score")
    sc.add_argument("files", nargs="*", default=["asr_v2_clean.jsonl", "polish_tidy-rag.jsonl", "polish_tidy-lora-s040.jsonl", "polish_tidy-lora-rag.jsonl", "polish_deep-cb.jsonl"])
    args = p.parse_args()

    if args.cmd == "score":
        cmd_score(LS_DIR, args.files)
    elif args.cmd == "asr-bench":
        cmd_asr_bench(LS_DIR, args.out)
    elif args.cmd == "polish-bench":
        mem = args.memory if ("rag" in args.profile or "lora" in args.profile) else None
        lora = args.lora if "lora" in args.profile else None
        scale = args.lora_scale if args.lora_scale is not None else (0.40 if "s040" in args.profile else 1.0)
        cmd_polish_bench(LS_DIR, args.profile, mem, lora_path=lora, lora_scale=scale, asr_name=args.asr, out_name=args.out)
    elif args.cmd == "mine-corpus":
        cmd_mine_corpus(args.out_dir, args.n, args.seed)
    elif args.cmd == "build-memory":
        cmd_build_memory(TRAIN_DIR)


if __name__ == "__main__":
    main()
