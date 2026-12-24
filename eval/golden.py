"""黄金回放：音频 → 正式版文字处理后的成品，改代码前后逐条比对。

  python -I eval/golden.py record   挑样本、转码、冻结词典快照，跑一遍写 expected.jsonl
  python -I eval/golden.py check    用当前代码再跑一遍：忠实模式成品逐字比对（不一致退出码 1），
                                    整理模式发给云端的 <terms> 只列出差异

识别、切段、去重叠、规范化、词典替换都走 Rust 生产函数（lib.rs 测试 golden_replay），这里不仿写。
整理模式的云端输出不确定，所以只锁定发给云端的输入（忠实成品 + <terms>）。
数据在 eval/corpus/golden/（不进 git）：wav/、dict/（词典快照）、list.txt、manifest.jsonl、expected.jsonl。
重活：会编译 Rust 测试并启动识别模型，不要和别的重活同时跑。
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TAURI = ROOT / "app" / "src-tauri"
LS_DIR = ROOT / "eval" / "corpus" / "bench_ls200"
GOLD = ROOT / "eval" / "corpus" / "golden"
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
DICT_FILES = ["words.json", "dictionary-v2.json", "learned.json", "vocab.json"]

# (档, 是否含英文词, 时长档) → 条数。时长超过 35 秒的才会切段，所以长句多挑几条。
PLAN = [
    ("long", True, "gt60", 3), ("long", False, "gt60", 1),
    ("long", True, "gt35", 2), ("long", False, "gt35", 1),
    ("long", True, "le35", 2), ("long", False, "le35", 1),
    ("short", True, "le35", 4), ("short", False, "le35", 4),
]


def bucket(ms: int) -> str:
    return "gt60" if ms > 60000 else ("gt35" if ms > 35000 else "le35")


def pick() -> list[dict]:
    rows = [json.loads(l) for l in (LS_DIR / "manifest.jsonl").open(encoding="utf-8")]
    out = []
    for stratum, en, dur, n in PLAN:
        hits = [r for r in rows if r["stratum"] == stratum and bucket(r["ms"]) == dur
                and bool(re.search(r"[A-Za-z]{3,}", r["reference"])) == en and r["ms"] <= 180000]
        hits.sort(key=lambda r: r["idx"])
        step = max(1, len(hits) // n)
        out += hits[::step][:n]
    return out


def to_wav(src: Path, dst: Path) -> None:
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-threads", "2", "-i", str(src), "-ac", "1", "-ar", "16000",
                    "-sample_fmt", "s16", "-map_metadata", "-1", "-fflags", "+bitexact", str(dst)],
                   check=True, creationflags=subprocess.CREATE_NO_WINDOW)


def run_replay(out: Path, exe: Path) -> list[dict]:
    env = dict(os.environ, CARGO_BUILD_JOBS="2", VALLEY_GOLDEN_LIST=str(GOLD / "list.txt"),
               VALLEY_GOLDEN_DICT=str(GOLD / "dict"), VALLEY_GOLDEN_OUT=str(out), VALLEY_REPLAY_EXE=str(exe))
    log = GOLD / "last-run.log"
    with log.open("w", encoding="utf-8") as f:
        code = subprocess.run(["cargo", "test", "--release", "--lib", "golden_replay", "--", "--ignored",
                               "--nocapture", "--test-threads", "1"], cwd=TAURI, env=env, stdout=f,
                              stderr=subprocess.STDOUT).returncode
    if code != 0:
        sys.exit(f"golden_replay 失败（退出码 {code}），见 {log}")
    return [json.loads(l) for l in out.open(encoding="utf-8") if l.strip()]


def record(exe: Path) -> None:
    (GOLD / "wav").mkdir(parents=True, exist_ok=True)
    (GOLD / "dict").mkdir(exist_ok=True)
    for name in DICT_FILES:
        if (DATA / name).exists():
            shutil.copy2(DATA / name, GOLD / "dict" / name)
    rows = pick()
    wavs = []
    with (GOLD / "manifest.jsonl").open("w", encoding="utf-8") as m:
        for r in rows:
            wav = GOLD / "wav" / f"{r['id']}.wav"
            if not wav.exists():
                to_wav(LS_DIR / r["audio"], wav)
            wavs.append(str(wav))
            m.write(json.dumps({"id": r["id"], "stratum": r["stratum"], "ms": r["ms"]}, ensure_ascii=False) + "\n")
    (GOLD / "list.txt").write_text("\n".join(wavs) + "\n", encoding="utf-8")
    got = run_replay(GOLD / "expected.jsonl", exe)
    segs = sum(1 for g in got if g["segments"] > 1)
    print(f"记录 {len(got)} 条（{segs} 条切了段），词典快照来自 {DATA}")
    for g in got:
        if g["error"]:
            print(f"  识别报错 {Path(g['wav']).stem}: {g['error']}")


def check(exe: Path) -> None:
    want = {g["wav"]: g for g in (json.loads(l) for l in (GOLD / "expected.jsonl").open(encoding="utf-8") if l.strip())}
    got = run_replay(GOLD / "actual.jsonl", exe)
    bad = 0
    for g in got:
        w = want.get(g["wav"])
        name = Path(g["wav"]).stem[:8]
        if w is None:
            print(f"  {name} 不在基线里")
            bad += 1
            continue
        if g["faithful"] != w["faithful"] or g["segments"] != w["segments"]:
            bad += 1
            print(f"  ✗ {name} 忠实成品不一致\n    基线：{w['faithful']}\n    现在：{g['faithful']}")
        if g["terms"] != w["terms"]:
            gone = [t for t in w["terms"] if t not in g["terms"]]
            new = [t for t in g["terms"] if t not in w["terms"]]
            print(f"  · {name} <terms> 变了：少了 {gone}，多了 {new}")
    print(f"忠实成品：{len(got) - bad}/{len(got)} 条一致")
    sys.exit(1 if bad else 0)


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("cmd", choices=["record", "check"])
    ap.add_argument("--exe", type=Path, default=ROOT / "app" / "release" / "valley.exe",
                    help="提供 --engine 的 valley.exe（默认正式版）")
    a = ap.parse_args()
    (record if a.cmd == "record" else check)(a.exe)


if __name__ == "__main__":
    main()
