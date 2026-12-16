"""山谷 Valley 识别与整理评测（bench_ls200，200 条：长短各 100）。

子命令（一次只跑一个重活，支持断点续跑）：
  asr-bench    : 用生产管线（Style::Clean + 切段 + prepare_for_asr）重跑 200 条；--model 换识别模型
  polish-bench : 在识别结果上跑云端整理（DeepSeek，生产 deep 档）；宽松护栏决定退回，严格护栏只记录
  score        : 算 sim / cer_core / term_recall / 退回数
本地整理（llama-server + LoRA）2026-12-15 已删，对应的 tidy 档、mine-corpus、build-memory 一并删除。
"""
from __future__ import annotations

import argparse
import difflib
import json
import os
from pathlib import Path
import re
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
LS_DIR = Path(__file__).resolve().parent / "corpus" / "bench_ls200"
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
        res = sess.run(arr, language="zh", timestamps="none", transcript_style="clean", vocabulary=ASR_VOCAB)
        tail_ms = (time.perf_counter() - t0) * 1000.0
        total_ms += tail_ms
        full = collapse_asr_loops(res.text.strip())
        text = drop_overlap(last_raw, full) if lead else full
        last_raw = full
        if text:
            parts.append(text)
    return "".join(parts), total_ms, tail_ms, len(cuts)


ASR_VOCAB: list[str] | None = None  # asr-bench --vocab 时填词典词（transcribe.cpp 词典加权）


def vocab_terms() -> list[str]:
    """词典里的正写（学到的排前面），给识别器做词典加权。"""
    out: list[str] = []
    for p in (DATA / "learned.json", DATA / "dictionary-v2.json", ROOT / "app" / "src" / "data" / "seed-aliases.json"):
        if not p.is_file():
            continue
        d = json.loads(p.read_text(encoding="utf-8"))
        for e in d.get("learned") or d.get("entries") or []:
            can = (e.get("canonical") or "").strip()
            if can and can not in out and e.get("status", "active") not in ("ignored", "rejected"):
                out.append(can)
    return out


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

def cmd_asr_bench(bench_dir: Path, out_name: str = "asr_v2_clean.jsonl", model_path: Path | None = None) -> None:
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
    model_path = model_path or MODEL_PATH
    print(f"[asr-bench] model={model_path.name} vocab={len(ASR_VOCAB or [])} terms", flush=True)
    with tc.Model(str(model_path), backend="cuda") as model:
        if ASR_VOCAB:
            print(f"[asr-bench] supports vocabulary: {model.supports('vocabulary')}", flush=True)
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


def cmd_polish_bench(bench_dir: Path, asr_name: str = "asr_v2_clean.jsonl", out_name: str | None = None) -> None:
    """云端整理（DeepSeek，生产 deep 档）跑 bench_ls200。宽松护栏 check_deep 决定退回，严格护栏只记录（strict_reasons）。"""
    profile = "deep-cb"
    asr_path = bench_dir / asr_name
    rows = [json.loads(l) for l in asr_path.read_text(encoding="utf-8").splitlines() if l.strip()]
    rules = pb.load_alias_rules()
    cfg = json.loads((DATA / "config.json").read_text(encoding="utf-8"))
    sys_p = extract_rust_const("DEEP_SYSTEM")
    shots = [(extract_rust_const(f"DEEP_EX{i}_U"), extract_rust_const(f"DEEP_EX{i}_A")) for i in (1, 2, 3)]
    chunk_chars = 1600

    base_msgs = [{"role": "system", "content": sys_p}]
    for u, a in shots:
        base_msgs.append({"role": "user", "content": u})
        base_msgs.append({"role": "assistant", "content": a})

    rust_guard = RustGuard()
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
            strict_reasons = []
            t0 = time.perf_counter()
            for ch in chunks:
                if not ch.strip():
                    continue
                ch_terms = list(terms[:12])
                if vocab is not None:
                    # 个人用词表的同音误听提示排最前，保证落在护栏认的前 12 个里
                    pairs = [f"{w}→{r}" for w, r, _ in vocab.hints(ch, limit=4)]
                    ch_terms = pairs + [t for t in ch_terms if t not in pairs]
                user_msg = f"<terms>{', '.join(ch_terms[:15])}</terms>\n<input>{ch}</input>" if ch_terms else f"<input>{ch}</input>"
                try:
                    pol = pb.call_remote_api(cfg, base_msgs + [{"role": "user", "content": user_msg}])
                    reasons = guard_deep_cb(ch, f"<output>{pol}</output>", pol)
                    if not reasons:
                        strict, _ = rust_guard.check(ch, pol, hits, ch_terms[:12])
                        strict_reasons.extend(strict)
                    if reasons:
                        fallbacks += 1
                        all_reasons.extend(reasons)
                        out_parts.append(ch)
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
                "used_fallback": fallbacks > 0, "guard_reasons": all_reasons, "strict_reasons": strict_reasons, "verdict": verdict,
                "paragraphs": final_text.count("\n\n") + 1, "ref_paragraphs": row["reference"].count("\n\n") + 1,
                "has_list": bool(re.search(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", final_text)),
                "ref_list": bool(re.search(r"(?m)^\s*(?:[1-9]\.|[-•*])\s+", row["reference"])),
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
        rust_guard.close()


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    ab = sub.add_parser("asr-bench")
    ab.add_argument("--out", default="asr_v2_clean.jsonl")
    ab.add_argument("--model", type=Path, default=None, help="识别模型 gguf（默认正式版满血模型）")
    ab.add_argument("--vocab", action="store_true", help="把词典正写作为 vocabulary 传给识别器")
    pb_p = sub.add_parser("polish-bench")
    pb_p.add_argument("--asr", default="asr_v2_clean.jsonl", help="输入的 ASR 结果文件")
    pb_p.add_argument("--out", default=None, help="输出文件名（默认 polish_<profile>.jsonl）")
    sc = sub.add_parser("score")
    sc.add_argument("files", nargs="*", default=["asr_v3_overlap.jsonl", "polish_cmp_full_cloud.jsonl"])
    args = p.parse_args()

    if args.cmd == "score":
        cmd_score(LS_DIR, args.files)
    elif args.cmd == "asr-bench":
        global ASR_VOCAB
        if args.vocab:
            ASR_VOCAB = vocab_terms()
        cmd_asr_bench(LS_DIR, args.out, args.model)
    elif args.cmd == "polish-bench":
        cmd_polish_bench(LS_DIR, asr_name=args.asr, out_name=args.out)

if __name__ == "__main__":
    main()
