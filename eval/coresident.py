"""识别模型和润色模型同时常驻时的延迟和显存（plan.md 13.1 第 10 条）。

照真实使用的顺序：识别模型先常驻，润色模型再用 llama.cpp --fit 按剩下的显存放层，放不下的留内存由 CPU 算。
每句：识别（逐字）→ 润色 → 防护，分别计时。只跑这一件重活。

  python -I eval/coresident.py --per-set 30 --polish Qwen3.5-4B-Q4_K_M.gguf
"""
import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import guard  # noqa: E402
import run_eval as ev  # noqa: E402


def vram() -> int:
    out = subprocess.run(["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"], capture_output=True, text=True).stdout
    return int(out.strip().splitlines()[0])


def pct(xs: list[int], q: float) -> int:
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(len(xs) * q))]


def main() -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("--per-set", type=int, default=30)
    ap.add_argument("--polish", default="Qwen3.5-4B-Q4_K_M.gguf")
    a = ap.parse_args()

    base = vram()
    model, session = ev.open_asr()
    session.run(next(ev.speechio_items(1))[2], language="zh", timestamps="none", transcript_style="verbatim")  # 预热
    with_asr = vram()
    polish = ev.Polisher(a.polish)
    polish("预热一下")
    both = vram()
    layers = polish.offload()
    print(json.dumps({"vram_base_mb": base, "with_asr_mb": with_asr, "with_both_mb": both, "gpu_layers": layers}, ensure_ascii=False), flush=True)

    rows = []
    for name, seg, pcm in ev.speechio_items(a.per_set):
        t0 = time.perf_counter()
        text = session.run(pcm, language="zh", timestamps="none", transcript_style="verbatim").text.strip()
        t1 = time.perf_counter()
        try:
            out = polish(text)
        except Exception as e:  # noqa: BLE001
            out = text
            print("润色失败", repr(e), flush=True)
        t2 = time.perf_counter()
        reasons = guard.check(text, out)
        rows.append({"set": name, "dur_s": seg["end"], "chars": len(text), "asr_ms": round((t1 - t0) * 1000),
                     "polish_ms": round((t2 - t1) * 1000), "guard": reasons})
        time.sleep(0.05)
    polish.close()

    asr = [r["asr_ms"] for r in rows]
    pol = [r["polish_ms"] for r in rows]
    tot = [r["asr_ms"] + r["polish_ms"] for r in rows]
    summary = {
        "model": a.polish, "n": len(rows), "gpu_layers": layers,
        "vram_mb": {"others": base, "asr_added": with_asr - base, "polish_added": both - with_asr, "total": both},
        "asr_ms": {"p50": pct(asr, 0.5), "p95": pct(asr, 0.95)},
        "polish_ms": {"p50": pct(pol, 0.5), "p95": pct(pol, 0.95)},
        "total_ms": {"p50": pct(tot, 0.5), "p95": pct(tot, 0.95)},
        "mean_audio_s": round(sum(r["dur_s"] for r in rows) / len(rows), 1),
        "mean_chars": round(sum(r["chars"] for r in rows) / len(rows), 1),
        "guard_rejected": sum(1 for r in rows if r["guard"]),
    }
    out_dir = ev.ROOT / "eval" / "results" / ("coresident-" + time.strftime("%Y%m%d-%H%M%S"))
    out_dir.mkdir(parents=True)
    (out_dir / "rows.jsonl").write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows), encoding="utf-8")
    (out_dir / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=1), encoding="utf-8")
    print("SUMMARY", json.dumps(summary, ensure_ascii=False), flush=True)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
