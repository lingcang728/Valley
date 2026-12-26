"""Phase 3 实测 PK：Cohere Transcribe 2.0 vs SenseVoiceSmall + 声学增益对照。

串行运行（每次只加载一个模型到 GPU，测完立刻释放），输出：
- 显存增量（nvidia-smi 实测，须 <= 3.0 GB）
- 单段识别耗时（p50 / p90）
- trap15 15 条真实翻车音频的逐条原文输出与字错率（cer_core）
- 声学增益对照：高增益录音（gain_db >= 20）在 raw(0dB) vs gentle(-21dBFS/22dB) vs current(-18dBFS/28dB) 下的识别差异
"""
from __future__ import annotations

import array
import json
import math
import os
import re
import statistics
import subprocess
import sys
import time
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUNTIME = ROOT / "runtime" / "transcribe.cpp"
DLL_DIR = RUNTIME / "transcribe-native-windows-x86_64-cuda"
TRAP_MANIFEST = ROOT / "eval" / "corpus" / "trap15" / "manifest.jsonl"
OUT_DIR = ROOT / "eval" / "results"

sys.path.insert(0, str(RUNTIME))
os.environ["PATH"] = str(DLL_DIR) + os.pathsep + os.environ.get("PATH", "")
os.environ.setdefault("TRANSCRIBE_LIBRARY", str(DLL_DIR / "transcribe.dll"))
os.add_dll_directory(str(DLL_DIR))
import transcribe_cpp  # noqa: E402


def gpu_mem_mb() -> int:
    try:
        out = subprocess.check_output(
            ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
            text=True, creationflags=subprocess.CREATE_NO_WINDOW,
        )
        return int(out.strip().splitlines()[0])
    except Exception:
        return -1


def load_wav_f32(path: Path) -> list[float]:
    with wave.open(str(path), "rb") as w:
        assert w.getframerate() == 16000 and w.getsampwidth() == 2 and w.getnchannels() == 1
        raw = w.readframes(w.getnframes())
    pcm16 = array.array("h")
    pcm16.frombytes(raw)
    return [s / 32768.0 for s in pcm16]


def condition_pcm(pcm: list[float], target_db: float, max_gain_db: float) -> tuple[array.array, float]:
    if not pcm:
        return array.array("f"), 0.0
    # 75Hz highpass (alpha=0.971 at 16kHz)
    hp = [0.0] * len(pcm)
    prev_x = 0.0
    prev_y = 0.0
    a = 0.971
    for i, x in enumerate(pcm):
        y = a * (prev_y + x - prev_x)
        hp[i] = y
        prev_x, prev_y = x, y
    frame = 320
    n_frames = len(hp) // frame
    if n_frames == 0:
        return array.array("f", hp), 0.0
    dbs = []
    for i in range(n_frames):
        seg = hp[i * frame:(i + 1) * frame]
        rms = math.sqrt(sum(s * s for s in seg) / frame)
        dbs.append(20.0 * math.log10(max(rms, 1e-6)))
    dbs.sort()
    floor_db = dbs[round((len(dbs) - 1) * 0.15)]
    first = next((i for i, d in enumerate(dbs) if d > floor_db + 5.0), len(dbs))
    start = int(len(dbs) * 0.65) if len(dbs) - first < 3 else first
    active = dbs[start:]
    speech_db = active[int(len(active) * 0.60)]
    raw_need = max(0.0, min(max_gain_db, target_db - speech_db))
    noise_cap = max(6.0, min(max_gain_db, -34.0 - floor_db))
    gain_db = min(raw_need, noise_cap) if raw_need > 1.0 else 0.0
    gain = 10.0 ** (gain_db / 20.0) if gain_db > 0.1 else 1.0
    out = [0.0] * 2560
    for s in hp:
        v = s * gain
        av = abs(v)
        if av > 0.85:
            v = math.copysign(0.85 + 0.13 * math.tanh((av - 0.85) / 0.13), v)
        out.append(v)
    out.extend([0.0] * 2560)
    return array.array("f", out), gain_db


def norm_cer_text(s: str) -> str:
    s = s.lower()
    s = re.sub(r"[\s，。！？；：、,.!?;:\-\"'（）()【】\[\]《》\n\r]", "", s)
    return s


def edit_distance(a: str, b: str) -> int:
    if len(a) < len(b):
        a, b = b, a
    prev = list(range(len(b) + 1))
    for i, ca in enumerate(a, 1):
        cur = [i] + [0] * len(b)
        for j, cb in enumerate(b, 1):
            cur[j] = min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (0 if ca == cb else 1))
        prev = cur
    return prev[-1]


def cer(hyp: str, ref: str) -> float:
    h, r = norm_cer_text(hyp), norm_cer_text(ref)
    if not r:
        return 0.0 if not h else 1.0
    return edit_distance(h, r) / len(r)


EVERYDAY = {
    "然后", "这个", "那个", "就是", "可以", "没有", "什么", "怎么", "因为", "所以",
    "现在", "今天", "明天", "昨天", "时候", "自己", "知道", "觉得", "一个", "一下",
    "我们", "你们", "他们", "大家", "还是", "但是", "如果", "已经", "需要", "可能",
}


def load_vocab(limit: int = 30) -> list[str]:
    """与 valley-text::vocab_bias::top_terms 相同的选取口径：Active、未删除、英文技术词优先、按 updated 降序。"""
    candidates = [
        Path(os.environ.get("APPDATA", "")) / "local.valley.voice" / "words.json",
        ROOT / "eval" / "corpus" / "golden" / "dict" / "words.json",
    ]
    data = None
    for p in candidates:
        if p.is_file():
            data = json.loads(p.read_text(encoding="utf-8"))
            break
    if not data:
        return []
    words = []
    for w in data.get("words", []):
        if w.get("deleted") or w.get("state", "active") != "active":
            continue
        term = str(w.get("canonical", "")).strip()
        if len(term) < 2 or term in EVERYDAY or term.isdigit():
            continue
        words.append((0 if any(c.isascii() and c.isalpha() for c in term) else 1, -int(w.get("updated", 0)), -len(term), term))
    words.sort()
    out, seen = [], set()
    for *_, term in words:
        key = term.lower()
        if key in seen:
            continue
        seen.add(key)
        out.append(term)
        if len(out) >= limit:
            break
    return out


def _norm_echo(s: str) -> str:
    return "".join(c.lower() for c in s if c.isalnum() and c not in "嗯呃啊")


def is_vocab_echo(text: str, vocab: list[str]) -> bool:
    parts = [p.strip() for p in re.split(r"[。！？!?；;\n]", text) if p.strip()]
    if not parts or not vocab:
        return False
    tail = _norm_echo(parts[-1])
    if not tail:
        return False
    terms = [t for t in (_norm_echo(v) for v in vocab) if t]
    if not terms:
        return False
    ok = [False] * (len(tail) + 1)
    ok[0] = True
    for i in range(len(tail)):
        if not ok[i]:
            continue
        for term in terms:
            if tail.startswith(term, i):
                ok[i + len(term)] = True
    return ok[-1]


def contains_any_term(text: str, vocab: list[str]) -> bool:
    norm = _norm_echo(text)
    return any(t and t in norm for t in (_norm_echo(v) for v in vocab))


def run_model_on_trap15(
    name: str,
    model_path: Path,
    rows: list[dict],
    language: str | None,
    vocab: list[str] | None = None,
) -> dict:
    mem0 = gpu_mem_mb()
    t_load0 = time.perf_counter()
    with transcribe_cpp.Model(str(model_path), backend="cuda") as model:
        load_ms = (time.perf_counter() - t_load0) * 1000
        mem_loaded = gpu_mem_mb()
        peak_mem = mem_loaded
        results = []
        latencies = []
        supports_vocab = bool(vocab) and model.supports("vocabulary")
        echoes = 0
        with model.session() as session:
            for r in rows:
                pcm_raw = load_wav_f32(Path(r["wav"]))
                pcm, gain_db = condition_pcm(pcm_raw, -18.0, 28.0)
                t0 = time.perf_counter()
                try:
                    if supports_vocab:
                        res = session.run(pcm, timestamps="none", language=language, vocabulary=vocab)
                    else:
                        res = session.run(pcm, timestamps="none", language=language)
                except Exception:
                    res = session.run(pcm, timestamps="none", language=None)
                hyp = res.text.strip()
                if supports_vocab and is_vocab_echo(hyp, vocab):
                    echoes += 1
                    try:
                        clean_res = session.run(pcm, timestamps="none", language=language)
                    except Exception:
                        clean_res = session.run(pcm, timestamps="none", language=None)
                    clean = clean_res.text.strip()
                    if not contains_any_term(clean, vocab):
                        hyp = clean
                dt_ms = (time.perf_counter() - t0) * 1000
                peak_mem = max(peak_mem, gpu_mem_mb())
                latencies.append(dt_ms)
                results.append({
                    "id": r["id"],
                    "ms": r["ms"],
                    "asr_ms": round(dt_ms, 1),
                    "hyp": hyp,
                    "ref": r["reference"],
                    "cer": round(cer(hyp, r["reference"]) * 100, 2),
                })
    mem_delta = max(0, peak_mem - mem0)
    avg_cer = statistics.mean(x["cer"] for x in results)
    p50 = statistics.median(latencies)
    p90 = sorted(latencies)[int(len(latencies) * 0.9)]
    print(f"\n=== {name} ({model_path.name}) vocab={len(vocab) if supports_vocab else 0} echoes={echoes} ===")
    print(f"load={load_ms:.0f}ms | vram_delta={mem_delta}MB (peak={peak_mem}MB) | p50={p50:.0f}ms p90={p90:.0f}ms | trap15_avg_cer={avg_cer:.2f}%")
    for idx, x in enumerate(results, 1):
        print(f"  [{idx:02d}] cer={x['cer']:5.1f}% {x['asr_ms']:5.0f}ms | HYP: {x['hyp'][:75]}")
    return {
        "name": name, "model": str(model_path), "load_ms": round(load_ms, 1),
        "vram_delta_mb": mem_delta, "peak_vram_mb": peak_mem,
        "p50_ms": round(p50, 1), "p90_ms": round(p90, 1), "vocab_terms": len(vocab) if supports_vocab else 0,
        "echoes_caught": echoes,
        "trap15_avg_cer": round(avg_cer, 2), "items": results,
    }


def run_gain_ab(model_path: Path, rows: list[dict]) -> dict:
    high_gain = [r for r in rows if r.get("gain_db", 0) >= 20.0][:8]
    profiles = [
        ("raw_0db", None),
        ("gentle_-21_22", (-21.0, 22.0)),
        ("current_-18_28", (-18.0, 28.0)),
    ]
    summary = {}
    with transcribe_cpp.Model(str(model_path), backend="cuda") as model:
        with model.session() as session:
            for pname, cfg in profiles:
                cers = []
                outs = []
                for r in high_gain:
                    pcm_raw = load_wav_f32(Path(r["wav"]))
                    if cfg is None:
                        pcm = array.array("f", [0.0] * 2560 + pcm_raw + [0.0] * 2560)
                    else:
                        pcm, _ = condition_pcm(pcm_raw, cfg[0], cfg[1])
                    res = session.run(pcm, timestamps="none", language="zh")
                    hyp = res.text.strip()
                    c = cer(hyp, r["reference"]) * 100
                    cers.append(c)
                    outs.append({"id": r["id"], "cer": round(c, 2), "hyp": hyp[:70]})
                avg_c = round(statistics.mean(cers), 2) if cers else 0.0
                summary[pname] = {"avg_cer": avg_c, "items": outs}
                print(f"[GAIN AB] {pname:16s} avg_cer={avg_c:.2f}%")
    return summary


def main() -> int:
    rows = [json.loads(l) for l in TRAP_MANIFEST.open(encoding="utf-8") if l.strip()]
    print(f"Loaded {len(rows)} trap15 recordings | transcribe_cpp={transcribe_cpp.__version__}")
    cohere = RUNTIME / "models" / "cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf"
    models_dir = Path(r"G:\build_cache\valley-models")
    vocab = load_vocab(30)
    print(f"Top-{len(vocab)} vocab: {vocab[:8]}{'...' if len(vocab) > 8 else ''}")

    report = {"models": [], "gain_ab": {}}
    candidates = [
        ("Cohere-2.0", cohere, "zh", None),
        ("Qwen3-ASR-0.6B-Q6_K (no vocab)", models_dir / "Qwen3-ASR-0.6B-Q6_K.gguf", "zh", None),
        ("Qwen3-ASR-0.6B-Q6_K (Top-30+echo guard)", models_dir / "Qwen3-ASR-0.6B-Q6_K.gguf", "zh", vocab),
        ("Qwen3-ASR-0.6B-Q4_K_M (Top-30+echo guard)", models_dir / "Qwen3-ASR-0.6B-Q4_K_M.gguf", "zh", vocab),
        ("Fun-ASR-Nano-2512-Q6_K", models_dir / "Fun-ASR-Nano-2512-Q6_K.gguf", "zh", vocab),
    ]
    for name, path, lang, v in candidates:
        if not path.exists():
            print(f"SKIP {name}: missing {path}")
            continue
        report["models"].append(run_model_on_trap15(name, path, rows, lang, v))

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    out_file = OUT_DIR / "mobile_pk_trap15_20261226.json"
    out_file.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"\nSaved report to {out_file}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
