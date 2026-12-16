"""评测：音频 → Cohere 识别（verbatim / clean），各自和参考文本比字错率。
默认数据是 SpeechIO 人工标注测试集（已切好句）：
  python -I eval/run_eval.py --per-set 150                  # 识别并打分，结果存 eval/results/<时间>/
  python -I eval/run_eval.py --from eval/results/<时间>      # 读上次识别结果，只重新打分
结果写到 eval/results/<时间>/：segments.jsonl（每段原文、识别、错误数）和 summary.json。
SpeechIO 参考文本是逐字稿，数字写成汉字、保留口水词。本地润色 2026-12-15 已删，整理评测见 local_loop.py。
"""
import argparse
import gc
import ctypes
import json
import os
import re
import sys
import time
import unicodedata
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

ROOT = Path(__file__).resolve().parent.parent
DL = ROOT / "runtime"
SPEECHIO = ROOT / "eval" / "data" / "speechio"
SPEECHIO_NAME = {
    "SPEECHIO_ASR_ZH00000": "视频会议、论坛演讲（经济金融）",
    "SPEECHIO_ASR_ZH00004": "罗振宇跨年演讲",
    "SPEECHIO_ASR_ZH00005": "李永乐讲堂",
    "SPEECHIO_ASR_ZH00010": "创业内幕播客",
    "SPEECHIO_ASR_ZH00011": "罗翔刑法课",
    "SPEECHIO_ASR_ZH00025": "石国鹏讲历史",
}
TC = DL / "transcribe.cpp"
MODEL = TC / "models" / "cohere-transcribe-2.0-Q8_0-FFN-Q4_K.gguf"
RUNTIME = TC / "transcribe-native-windows-x86_64-cuda" / "transcribe.dll"
SR = 16000

# ---------------------------------------------------------------- 文本规范化与字错率

PUNCT = re.compile(r"[\s　-〿＀-／：-＠［-｀｛-･!-/:-@\[-`{-~·…—“”‘’、]+")


def norm(text: str) -> str:
    """去标点和空白，全角转半角，拉丁字母转小写。数字写法不统一，不在这里改。"""
    t = unicodedata.normalize("NFKC", text).lower()
    return PUNCT.sub("", t)


DIG = "零一二三四五六七八九"


def _int_cn(n: int) -> str:
    if n == 0:
        return "零"
    out, units4 = "", ["", "万", "亿", "万亿"]
    parts = []
    while n:
        parts.append(n % 10000)
        n //= 10000
    for i in range(len(parts) - 1, -1, -1):
        p = parts[i]
        if p == 0:
            if out and not out.endswith("零"):
                out += "零"
            continue
        seg, zero = "", False
        for j, u in ((1000, "千"), (100, "百"), (10, "十"), (1, "")):
            d = p // j % 10
            if d == 0:
                zero = bool(seg)
            else:
                seg += ("零" if zero else "") + DIG[d] + u
                zero = False
        if out and p < 1000 and not out.endswith("零"):
            out += "零"
        out += seg + units4[i]
    out = out.rstrip("零")
    return out[1:] if out.startswith("一十") else out


def spoken_numbers(text: str) -> str:
    """SpeechIO 的参考文本把数字写成汉字。识别结果里的阿拉伯数字按读法换成汉字再比。"""
    t = unicodedata.normalize("NFKC", text)
    t = re.sub(r"(\d+(?:\.\d+)?)%", lambda m: "百分之" + m.group(1), t)
    t = re.sub(r"(\d{4})(?=年)", lambda m: "".join(DIG[int(c)] for c in m.group(1)), t)
    def num(m):
        a, *rest = m.group(0).split(".")
        head = "".join(DIG[int(c)] for c in a) if len(a) > 1 and a.startswith("0") else _int_cn(int(a))
        return head + "".join("点" + "".join(DIG[int(c)] for c in b) for b in rest)  # 2.15.0 → 二点一五点零
    return re.sub(r"\d+(?:\.\d+)*", num, t.replace(",", ""))


def units(text: str) -> list[str]:
    """中文按字，英文按词，数字按连续数字串；标点和空白不计。混合错误率（MER）的常见口径。"""
    t = unicodedata.normalize("NFKC", text).lower()
    return re.findall(r"[a-z]+(?:'[a-z]+)?|[0-9]+|[^\W_a-z0-9]", t)


def edit_ops(ref: list[str], hyp: list[str]) -> dict:
    n, m = len(ref), len(hyp)
    prev = list(range(m + 1))
    ops_prev = [(0, 0, j) for j in range(m + 1)]  # (sub, del, ins)
    for i in range(1, n + 1):
        cur = [i] + [0] * m
        ops_cur = [(0, i, 0)] + [(0, 0, 0)] * m
        for j in range(1, m + 1):
            if ref[i - 1] == hyp[j - 1]:
                cur[j], ops_cur[j] = prev[j - 1], ops_prev[j - 1]
                continue
            s, d, ins = prev[j - 1] + 1, prev[j] + 1, cur[j - 1] + 1
            best = min(s, d, ins)
            cur[j] = best
            if best == s:
                o = ops_prev[j - 1]; ops_cur[j] = (o[0] + 1, o[1], o[2])
            elif best == d:
                o = ops_prev[j]; ops_cur[j] = (o[0], o[1] + 1, o[2])
            else:
                o = ops_cur[j - 1]; ops_cur[j] = (o[0], o[1], o[2] + 1)
        prev, ops_prev = cur, ops_cur
    s, d, i = ops_prev[m]
    return {"n": n, "sub": s, "del": d, "ins": i, "err": s + d + i}


def score(ref: str, hyp: str) -> dict:
    return edit_ops(units(ref), units(hyp))


# ---------------------------------------------------------------- 识别

def open_asr():
    os.environ["TRANSCRIBE_LIBRARY"] = str(RUNTIME)
    os.add_dll_directory(str(RUNTIME.parent))
    for name in ("cudart64_12.dll", "cublas64_12.dll", "cublasLt64_12.dll", "ggml-cuda.dll"):
        ctypes.WinDLL(str(RUNTIME.parent / name))
    sys.path.insert(0, str(TC))
    import transcribe_cpp as asr
    model = asr.Model(MODEL, backend="cuda")
    return model, model.session(n_threads=2)


# ---------------------------------------------------------------- 主流程

def speechio_items(per_set: int):
    """每个子集按 segment_id 排序后等距取 per_set 句，结果可复现。"""
    import io as _io
    import wave

    import numpy as np
    import pyarrow.parquet as pq

    for d in sorted(SPEECHIO.glob("SPEECHIO_ASR_ZH*")):
        f = d / "test.parquet"
        if not f.exists():
            continue
        t = pq.read_table(f, columns=["segment_id", "text", "duration", "audio"]).to_pylist()
        t.sort(key=lambda r: r["segment_id"])
        step = max(1, len(t) // per_set)
        for r in t[::step][:per_set]:
            with wave.open(_io.BytesIO(r["audio"]["bytes"])) as w:
                assert w.getframerate() == SR and w.getsampwidth() == 2
                pcm = np.frombuffer(w.readframes(w.getnframes()), dtype=np.int16).astype(np.float32) / 32768
                if w.getnchannels() > 1:
                    pcm = pcm.reshape(-1, w.getnchannels()).mean(axis=1)
            yield d.name, {"id": r["segment_id"], "start": 0.0, "end": float(r["duration"]), "ref": r["text"]}, pcm


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--per-set", type=int, default=150, help="SpeechIO 每个子集取几句")
    ap.add_argument("--from", dest="from_dir", default="", help="读这次结果里的识别文本，跳过识别（只重新打分）")
    a = ap.parse_args()

    out_dir = ROOT / "eval" / "results" / time.strftime("%Y%m%d-%H%M%S")
    out_dir.mkdir(parents=True)
    metas: dict[str, dict] = {}
    if a.from_dir:
        src = Path(a.from_dir)
        rows = [json.loads(l) for l in (src / "segments.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
        rows = [{k: v for k, v in r.items() if not k.startswith(("polished", "guard")) and not k.endswith("_score")} for r in rows]
        metas = json.loads((src / "metas.json").read_text(encoding="utf-8"))
        source = json.loads((src / "summary.json").read_text(encoding="utf-8")).get("source", "speechio")
    else:
        # 先全部识别，再打分。
        model, session = open_asr()
        rows = []

        def asr(pcm):
            out = {}
            for style in ("verbatim", "clean"):
                t0 = time.perf_counter()
                out[style] = session.run(pcm, language="zh", timestamps="none", transcript_style=style).text.strip()
                out[f"{style}_ms"] = round((time.perf_counter() - t0) * 1000)
            time.sleep(0.05)  # 留一点喘息，不让显卡一直满载
            return out

        source = "speechio"
        last = None
        for name, seg, pcm in speechio_items(a.per_set):
            if name != last:
                metas[name] = {"title": SPEECHIO_NAME.get(name, name), "subtitle_lang": "speechio", "human_subtitle": True}
                if last:
                    print(f"识别完 {last}", flush=True)
                last = name
            rows.append({"bv": name, **seg, **asr(pcm)})
        print(f"识别完 {last}", flush=True)
        del session, model
        gc.collect()
    (out_dir / "metas.json").write_text(json.dumps(metas, ensure_ascii=False, indent=1), encoding="utf-8")

    totals: dict[str, dict] = {}
    per_video = []
    vts: dict[str, dict] = {}
    with open(out_dir / "segments.jsonl", "w", encoding="utf-8") as f:
        for row in rows:
            vt = vts.setdefault(row["bv"], {})
            for k in ("verbatim", "clean"):
                if k in row:
                    sc = score(row["ref"], spoken_numbers(row[k]) if source == "speechio" else row[k])
                    row[f"{k}_score"] = sc
                    for bucket in (vt, totals):
                        t = bucket.setdefault(k, {"n": 0, "sub": 0, "del": 0, "ins": 0, "err": 0})
                        for x in t:
                            t[x] += sc[x]
            f.write(json.dumps(row, ensure_ascii=False) + "\n")
    for bv, vt in vts.items():
        meta = metas[bv]
        per_video.append({"bv": bv, "title": meta.get("title"), "owner": meta.get("owner"), "subtitle_lang": meta.get("subtitle_lang"),
                          "human_subtitle": meta.get("human_subtitle"),
                          **{k: round(x["err"] / max(1, x["n"]) * 100, 2) for k, x in vt.items()}})
        print(json.dumps(per_video[-1], ensure_ascii=False), flush=True)

    summary = {"source": source, "per_set": a.per_set if source == "speechio" else None, "videos": per_video,
               "overall": {k: {**x, "cer": round(x["err"] / max(1, x["n"]) * 100, 2)} for k, x in totals.items()}}
    (out_dir / "summary.json").write_text(json.dumps(summary, ensure_ascii=False, indent=1), encoding="utf-8")
    print("SUMMARY", json.dumps(summary["overall"], ensure_ascii=False), flush=True)
    print("OUT", out_dir, flush=True)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
