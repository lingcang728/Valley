"""本人声音 200 条离线基准集（bench200）：构建、串行 ASR 回放；也是 local_loop.py 共用的文本规则与 API 调用。

  python -I eval/personal_bench.py build    # 分层抽样 200 条并永久归档到 eval\\corpus\\bench200
  python -I eval/personal_bench.py asr      # 串行跑生产版 valley.exe --engine（Cohere 2）
整理评测改用 local_loop.py polish-bench（云端）；本地 Qwen 润色 2026-12-15 已删。
"""
import argparse
from collections import Counter
from contextlib import closing
import json
import os
from pathlib import Path
import random
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import time
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import diagnose_history as diag  # noqa: E402

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
DB = DATA / "history.sqlite3"
TYPELESS_REC = Path(os.environ["APPDATA"]) / "Typeless.exe" / "Recordings"
BENCH_DIR = Path(__file__).resolve().parent / "corpus" / "bench200"

VALLEY_EXE = ROOT / "app" / "release" / "valley.exe"
ASR_RUNTIME = ROOT / "runtime" / "transcribe.cpp" / "transcribe-native-windows-x86_64-cuda"
ASR_MODEL = ROOT / "runtime" / "transcribe.cpp" / "models" / "cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf"

LATIN_RE = re.compile(r"[A-Za-z][A-Za-z0-9._+-]{2,}")
RE_THINK = re.compile(r"(?s)<think>.*?</think>")
RE_OUT = re.compile(r"(?s)<output>(.*?)(?:</output>|$)")

# ------------------------------------------------------------------ 1. 构建 200 条分层基准集

def cmd_build(bench_dir: Path, seed: int) -> None:
    rng = random.Random(seed)
    clips_dir = bench_dir / "audio"
    clips_dir.mkdir(parents=True, exist_ok=True)

    with closing(sqlite3.connect(DB.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        rows = db.execute(
            """SELECT id, started, ms, body FROM entries
               WHERE source='typeless' AND kind='voice_transcript'
                 AND has_audio=1 AND length(trim(body)) >= 5
               ORDER BY started DESC"""
        ).fetchall()

    valid = []
    for r in rows:
        ogg = TYPELESS_REC / f"{r['id']}.ogg"
        if ogg.is_file() and ogg.stat().st_size > 1000:
            item = dict(r)
            item["has_latin"] = bool(LATIN_RE.search(item["body"]))
            item["ogg"] = ogg
            valid.append(item)

    buckets = {
        "short": [x for x in valid if 3000 <= x["ms"] < 8000],
        "medium": [x for x in valid if 8000 <= x["ms"] < 25000 and not x["has_latin"]],
        "long": [x for x in valid if 25000 <= x["ms"] <= 90000],
        "mixed_en": [x for x in valid if 5000 <= x["ms"] <= 75000 and x["has_latin"]],
    }
    quotas = [("mixed_en", 60), ("long", 50), ("medium", 50), ("short", 40)]

    picked: list[dict] = []
    seen: set[str] = set()
    for name, quota in quotas:
        pool = [x for x in buckets[name] if x["id"] not in seen]
        # 优先近期 + 全局均衡：一半从近 2000 条抽，一半从全量抽
        recent = pool[: min(len(pool), 800)]
        older = pool[min(len(pool), 800) :]
        rng.shuffle(recent)
        rng.shuffle(older)
        half = quota // 2
        chosen = recent[:half] + older[: quota - min(half, len(recent))]
        if len(chosen) < quota:
            rest = [x for x in recent[half:] + older[quota - min(half, len(recent)) :] if x["id"] not in {c["id"] for c in chosen}]
            chosen.extend(rest[: quota - len(chosen)])
        for c in chosen:
            seen.add(c["id"])
            picked.append({**c, "stratum": name})

    manifest_lines = []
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
            "has_latin": item["has_latin"],
            "reference": item["body"],
            "audio": f"audio/{item['id']}.ogg",
        }
        manifest_lines.append(json.dumps(rec, ensure_ascii=False))

    (bench_dir / "manifest.jsonl").write_text("\n".join(manifest_lines) + "\n", encoding="utf-8")
    dist = Counter(x["stratum"] for x in picked)
    total_min = sum(x["ms"] for x in picked) / 60000.0
    print(f"Built {len(picked)} clips ({total_min:.1f} min) in {bench_dir} | copied={copied} | strata={dict(dist)}")


# ------------------------------------------------------------------ 2. 串行离线 ASR 回放（生产 valley.exe --engine）

def decode_ogg_pcm16k(ogg_path: Path) -> bytes:
    """单线程 CPU 解码为 16kHz 单声道 f32le PCM。"""
    proc = subprocess.run(
        [
            "ffmpeg", "-v", "error", "-threads", "2",
            "-i", str(ogg_path),
            "-ar", "16000", "-ac", "1", "-f", "f32le", "-",
        ],
        capture_output=True,
        check=True,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    return proc.stdout


def read_engine_reply(proc: subprocess.Popen) -> dict:
    mark = "@@VALLEY "
    assert proc.stdout is not None
    while True:
        line = proc.stdout.readline()
        if not line:
            raise RuntimeError("valley --engine 提前退出")
        text = line.decode("utf-8", "replace")
        pos = text.find(mark)
        if pos != -1:
            return json.loads(text[pos + len(mark) :])


def chunk_pcm_f32le(pcm: bytes, max_sec: float = 26.0, min_sec: float = 16.0) -> list[bytes]:
    """对 >28s 长音频按 100ms 窗最低能量谷切段，模拟山谷真实长口述分段，避免 Cohere 单次超窗截断。"""
    sr = 16000
    n_samples = len(pcm) // 4
    if n_samples <= int(28.0 * sr):
        return [pcm]
    import array
    samples = array.array("f")
    samples.frombytes(pcm)
    win = sr // 10  # 100ms
    chunks: list[bytes] = []
    pos = 0
    while pos < n_samples:
        rem = n_samples - pos
        if rem <= int(28.0 * sr):
            chunks.append(pcm[pos * 4 :])
            break
        lo = pos + int(min_sec * sr)
        hi = min(n_samples - win, pos + int(max_sec * sr))
        best_pos = hi
        best_e = float("inf")
        step = win // 2
        for cur in range(lo, hi, step):
            e = 0.0
            for k in range(cur, cur + win, 4):
                v = samples[k]
                e += v * v
            if e < best_e:
                best_e = e
                best_pos = cur + win // 2
        chunks.append(pcm[pos * 4 : best_pos * 4])
        pos = best_pos
    return chunks


def transcribe_clip(proc: subprocess.Popen, ogg_path: Path, req_id: int) -> tuple[str, int, bool, str]:
    pcm = decode_ogg_pcm16k(ogg_path)
    parts = chunk_pcm_f32le(pcm)
    texts = []
    total_ms = 0
    assert proc.stdin is not None
    for seg_i, chunk in enumerate(parts):
        n_samples = len(chunk) // 4
        if n_samples < 1600:
            continue
        head = struct.pack("<BIQQ", 1, n_samples, req_id + 1, seg_i)
        proc.stdin.write(head)
        proc.stdin.write(chunk)
        proc.stdin.flush()
        rep = read_engine_reply(proc)
        total_ms += int(rep.get("ms", 0))
        if not rep.get("ok"):
            return "".join(texts), total_ms, False, rep.get("error", "")
        t = (rep.get("text") or "").strip()
        if t:
            if texts and texts[-1][-1:].isascii() and texts[-1][-1:].isalnum() and t[0].isascii() and t[0].isalnum():
                texts.append(" " + t)
            else:
                texts.append(t)
    return "".join(texts), total_ms, True, ""


def cmd_asr(bench_dir: Path, limit: int | None, rechunk_long: bool = False) -> None:
    manifest = [json.loads(l) for l in (bench_dir / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    if limit:
        manifest = manifest[:limit]

    out_path = bench_dir / "asr_raw.jsonl"
    existing: dict[str, dict] = {}
    if rechunk_long and out_path.is_file():
        for l in out_path.read_text(encoding="utf-8").splitlines():
            if l.strip():
                r = json.loads(l)
                existing[r["id"]] = r

    todo = [m for m in manifest if (not rechunk_long or m["ms"] > 28000 or m["id"] not in existing)]
    print(f"Starting valley.exe --engine for {len(todo)}/{len(manifest)} clips (rechunk_long={rechunk_long})...", flush=True)
    proc = subprocess.Popen(
        [str(VALLEY_EXE), "--engine", str(ASR_RUNTIME), str(ASR_MODEL)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    try:
        ready = read_engine_reply(proc)
        if not ready.get("ready"):
            raise RuntimeError(f"ASR 初始化失败: {ready}")
        print(f"Engine ready in {ready.get('ms')} ms", flush=True)

        distill_path = bench_dir / "distill_asr.jsonl"
        results = []
        distill = []
        t_all = time.perf_counter()
        done_new = 0

        for i, item in enumerate(manifest):
            if rechunk_long and item["ms"] <= 28000 and item["id"] in existing:
                rec = existing[item["id"]]
            else:
                raw_asr, asr_ms, ok, err = transcribe_clip(proc, bench_dir / item["audio"], i)
                sim, cov = diag.sim_and_cov(raw_asr, item["reference"])
                rec = {
                    **item,
                    "raw_asr": raw_asr,
                    "asr_ms": asr_ms,
                    "asr_ok": ok,
                    "asr_error": err,
                    "raw_sim": round(sim, 3),
                    "raw_cov": round(cov, 3),
                }
                done_new += 1
                if done_new % 20 == 0 or done_new == len(todo):
                    print(f"  [{done_new:3d}/{len(todo)}] elapsed={time.perf_counter()-t_all:.1f}s", flush=True)
            results.append(rec)
            if rec["raw_asr"].strip():
                distill.append({
                    "messages": [
                        {"role": "system", "content": "你是语音听写整理器。将 <input> 中的口语识别原文整理为干净、准确、分段的书面文字，修正专有名词和同音错字，去掉无意义口水词、重复和改口残句，保持原意、数字与否定不变。只输出 <output>整理后的文字</output>。"},
                        {"role": "user", "content": f"<input>{rec['raw_asr']}</input>"},
                        {"role": "assistant", "content": f"<output>{item['reference']}</output>"},
                    ],
                    "meta": {"id": item["id"], "stratum": item["stratum"], "ms": item["ms"]},
                })

        out_path.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in results) + "\n", encoding="utf-8")
        distill_path.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in distill) + "\n", encoding="utf-8")
        for st in ("short", "medium", "long", "mixed_en"):
            sub = [r for r in results if r["stratum"] == st]
            if sub:
                print(
                    f"  {st:10s} n={len(sub):2d} avg_raw_sim={sum(x['raw_sim'] for x in sub)/len(sub)*100:.1f}% "
                    f"avg_raw_cov={sum(x['raw_cov'] for x in sub)/len(sub)*100:.1f}%"
                )
        avg_s = sum(x["raw_sim"] for x in results) / len(results)
        avg_c = sum(x["raw_cov"] for x in results) / len(results)
        print(f"Overall ({len(results)} clips): avg_raw_sim={avg_s*100:.1f}% avg_raw_cov={avg_c*100:.1f}%")
    finally:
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


# ------------------------------------------------------------------ 3. 串行离线润色评测（本地 Qwen3.5-4B）

# 生产文本规则 + 词典替换（Python 轻量镜像，确保和 Rust 一致）
FILLER_LEAD = re.compile(r"(^|[，。！？、；：,.!?;:\s])[嗯呃唔]+[，、,\s]*")
FILLER_IN = re.compile(r"[嗯呃]+")
DANGLE = re.compile(r"[，、,]+([。！？.!?])")
HEAD_PUNC = re.compile(r"^[，、,。\s]+")


def normalize_text(s: str) -> str:
    t = FILLER_LEAD.sub(r"\1", s)
    t = FILLER_IN.sub("", t)
    t = DANGLE.sub(r"\1", t)
    t = HEAD_PUNC.sub("", t)
    return t if t.strip() else s


def load_alias_rules() -> list[tuple[re.Pattern, str]]:
    entries = []
    for p in (DATA / "learned.json", DATA / "dictionary-v2.json", ROOT / "app" / "src" / "data" / "seed-aliases.json"):
        if not p.is_file():
            continue
        d = json.loads(p.read_text(encoding="utf-8"))
        entries.extend(d.get("learned") or d.get("entries") or [])
    pairs = []
    for e in entries:
        can = (e.get("canonical") or "").strip()
        if not can:
            continue
        for form in [can, *(e.get("aliases") or [])]:
            f = form.strip()
            if not f:
                continue
            pairs.append((f, can))
    # 长模式优先
    pairs.sort(key=lambda x: len(x[0]), reverse=True)
    compiled = []
    seen = set()
    for f, can in pairs:
        k = f.lower()
        if k in seen:
            continue
        seen.add(k)
        esc = re.escape(f)
        if f[0].isascii() and f[0].isalnum():
            esc = r"(?<![A-Za-z0-9])" + esc
        if f[-1].isascii() and f[-1].isalnum():
            esc = esc + r"(?![A-Za-z0-9])"
        compiled.append((re.compile(esc, re.I), can))
    return compiled


def apply_dict(text: str, rules: list[tuple[re.Pattern, str]]) -> tuple[str, list[str]]:
    out = text
    hits = []
    for pat, can in rules:
        if pat.search(out):
            out = pat.sub(can, out)
            if can not in hits:
                hits.append(can)
    return out, hits


def split_chunks(text: str, max_chars: int) -> list[str]:
    if len(text) <= max_chars:
        return [text]
    sents, cur = [], []
    for ch in text:
        cur.append(ch)
        if ch in "。？！?!\n":
            sents.append("".join(cur))
            cur = []
    if cur:
        sents.append("".join(cur))
    chunks, buf = [], ""
    for s in sents:
        if len(s) > max_chars:
            if buf:
                chunks.append(buf)
                buf = ""
            for i in range(0, len(s), max_chars):
                chunks.append(s[i : i + max_chars])
        elif len(buf) + len(s) > max_chars and buf:
            chunks.append(buf)
            buf = s
        else:
            buf += s
    if buf:
        chunks.append(buf)
    return chunks


def extract_output(raw: str) -> str:
    cleaned = RE_THINK.sub("", raw)
    m = RE_OUT.search(cleaned)
    return m.group(1).strip() if m else cleaned.strip()


def call_remote_api(cfg: dict, messages: list[dict]) -> str:
    base = cfg["api_base"].strip().rstrip("/")
    url = base if base.endswith("/chat/completions") else f"{base}/chat/completions"
    body = json.dumps({
        "model": cfg["api_model"].strip(),
        "temperature": 0.1,
        "messages": messages,
    }).encode("utf-8")
    headers = {"Content-Type": "application/json"}
    if cfg.get("api_key", "").strip():
        headers["Authorization"] = f"Bearer {cfg['api_key'].strip()}"
    req = urllib.request.Request(url, data=body, headers=headers)
    with urllib.request.urlopen(req, timeout=30) as resp:
        data = json.loads(resp.read().decode("utf-8"))
    return extract_output(data["choices"][0]["message"]["content"])


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bench-dir", type=Path, default=BENCH_DIR)
    sub = parser.add_subparsers(dest="cmd", required=True)

    b = sub.add_parser("build")
    b.add_argument("--seed", type=int, default=42)

    a = sub.add_parser("asr")
    a.add_argument("--limit", type=int, default=None)
    a.add_argument("--rechunk-long", action="store_true")

    args = parser.parse_args()
    if args.cmd == "build":
        cmd_build(args.bench_dir, args.seed)
    elif args.cmd == "asr":
        cmd_asr(args.bench_dir, args.limit, args.rechunk_long)


if __name__ == "__main__":
    main()
