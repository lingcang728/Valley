"""阶段 1.5 盲评：从本机历史库挑真实口述，做成一张能直接打开的网页。

  python -I eval/blind_eval.py build [--out <目录>]   生成网页（默认桌面「山谷盲评-日期」）
  python -I eval/blind_eval.py score <导出的结果.json>  按答案和底牌统计三张表

三张表（都只用正式版已经上屏过的真实输出，不调用云端）：
  A 忠实 vs 整理：短 / 中 / 长各 10 条，同一句的两个版本打乱成甲乙，标「意思错没错」和「愿意发哪份」。
  B 严格护栏：整理输出里过不了严格护栏 check_with_terms（valley.exe --guard）的，最多 20 条，标「真改错 / 误杀」。
  C 山谷 vs Typeless：双录短 / 中 / 长各 10 条，两份成品打乱成甲乙，标法同 A，用于 Typeless 退出线。
原音从 Typeless 双录（只读）复制到输出目录，网页里能播放。底牌另存在 eval/corpus/blind/<日期>/key.json。
"""
from __future__ import annotations

import argparse
import base64
import datetime as dt
import difflib
import html
import json
import os
import random
import shutil
import sqlite3
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
TYPELESS_REC = Path(os.environ["APPDATA"]) / "Typeless.exe" / "Recordings"
PROMPT = "deep-v5+cb+screen"  # 现在正式版用的整理提示词（polish.rs DEEP_PROMPT_VER）
STRATA = [("short", "短"), ("mid", "中"), ("long", "长")]
SEED = 20261216
REASON_GLOSS = {
    "删多了": "整理删掉的字占原话的比例超过上限",
    "数字": "数字变了",
    "否定": "否定词的种类变了",
    "否定次数": "否定词的个数变了",
    "中文幻觉": "出现了原话里没有的连续汉字",
    "丢了": "原话里的英文词或专名整理后没了",
    "多了": "整理多出了原话里没有的英文词或专名",
    "路径": "原话里的文件名或路径整理后没了",
    "引号": "原话里引号中的内容整理后没了",
}


def stratum(ms: int) -> str:
    return "short" if ms <= 15000 else ("mid" if ms <= 45000 else "long")


def load_pool() -> list[dict]:
    db = sqlite3.connect(f"file:{DATA / 'history.sqlite3'}?mode=ro", uri=True)
    rows = db.execute(
        "SELECT e.id, e.started, e.ms, e.draft, e.body, e.meta_json, t.id, t.body "
        "FROM entries e LEFT JOIN pairs p ON p.v=e.id LEFT JOIN entries t ON t.id=p.t "
        "WHERE e.source='valley' AND e.kind='deep' ORDER BY e.started"
    ).fetchall()
    pool = []
    for vid, started, ms, draft, body, meta, tid, tbody in rows:
        m = json.loads(meta or "{}")
        if m.get("prompt_ver") != PROMPT or not draft.strip():
            continue
        audio = TYPELESS_REC / f"{tid}.ogg" if tid else None
        pool.append({
            "vid": vid, "started": started, "ms": ms, "stratum": stratum(ms), "draft": draft, "body": body,
            "hits": m.get("terms_hit") or [], "cands": m.get("terms_candidates") or [],
            "tid": tid, "typeless": tbody, "audio": audio if audio and audio.is_file() else None,
        })
    return pool


def strict_reasons(pool: list[dict], exe: Path) -> None:
    proc = subprocess.Popen([str(exe), "--guard"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                            text=True, encoding="utf-8", creationflags=subprocess.CREATE_NO_WINDOW)
    for r in pool:
        if r["body"] == r["draft"]:
            r["strict"] = []
            continue
        # 和 local_loop.py polish-bench 记 strict_reasons 的传法一致
        proc.stdin.write(json.dumps({"src": r["draft"], "out": r["body"], "dict": r["hits"],
                                     "allowed": r["cands"][:12]}, ensure_ascii=False) + "\n")
        proc.stdin.flush()
        r["strict"] = json.loads(proc.stdout.readline())["reasons"]
    proc.stdin.close()
    proc.wait(timeout=10)


def per_stratum(rows: list[dict], n: int, rng: random.Random, avoid: set[str] = frozenset()) -> list[dict]:
    out = []
    for key, _ in STRATA:
        group = [r for r in rows if r["stratum"] == key]
        fresh = [r for r in group if r["vid"] not in avoid]
        rest = [r for r in group if r["vid"] in avoid]
        rng.shuffle(fresh)
        rng.shuffle(rest)
        out += (fresh + rest)[:n]
    return out


def diff_html(a: str, b: str, mark_a: str, mark_b: str) -> tuple[str, str]:
    sm = difflib.SequenceMatcher(None, a, b, autojunk=False)
    xa, xb = [], []
    for op, i1, i2, j1, j2 in sm.get_opcodes():
        sa, sb = html.escape(a[i1:i2]), html.escape(b[j1:j2])
        if op == "equal":
            xa.append(sa)
            xb.append(sb)
            continue
        if sa:
            xa.append(f'<span class="{mark_a}">{sa}</span>')
        if sb:
            xb.append(f'<span class="{mark_b}">{sb}</span>')
    return "".join(xa).replace("\n", "<br>"), "".join(xb).replace("\n", "<br>")


def build(out_dir: Path, exe: Path) -> None:
    pool = load_pool()
    strict_reasons(pool, exe)
    rng = random.Random(SEED)
    heard = [r for r in pool if r["audio"]]
    a_rows = per_stratum([r for r in heard if r["body"] != r["draft"]], 10, rng)
    c_rows = per_stratum([r for r in heard if r["typeless"]], 10, rng, avoid={r["vid"] for r in a_rows})
    failed = [r for r in pool if r.get("strict")]
    rng.shuffle(failed)
    # 最多 20 条，按短中长比例分配，每档至少保留能拿到的 4 条
    quota = {k: min(4, sum(1 for r in failed if r["stratum"] == k)) for k, _ in STRATA}
    while sum(quota.values()) < min(20, len(failed)):
        for k, _ in STRATA:
            if sum(quota.values()) < min(20, len(failed)) and quota[k] < sum(1 for r in failed if r["stratum"] == k):
                quota[k] += 1
    b_rows = [r for k, _ in STRATA for r in [x for x in failed if x["stratum"] == k][:quota[k]]]

    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "audio").mkdir(exist_ok=True)
    key_dir = ROOT / "eval" / "corpus" / "blind" / out_dir.name.split("-")[-1]
    key_dir.mkdir(parents=True, exist_ok=True)
    label = dict(STRATA)
    data = {"A": [], "B": [], "C": []}
    key = {"A": {}, "C": {}}

    def audio_for(r: dict, item_id: str) -> str | None:
        if not r["audio"]:
            return None
        shutil.copy2(r["audio"], out_dir / "audio" / f"{item_id}.ogg")
        return f"audio/{item_id}.ogg"

    for table, rows, names in (("A", a_rows, ("忠实", "整理")), ("C", c_rows, ("山谷", "Typeless"))):
        for i, r in enumerate(rows, 1):
            item_id = f"{table}{i:02d}"
            texts = {"忠实": r["draft"], "整理": r["body"], "山谷": r["body"], "Typeless": r["typeless"]}
            order = list(names)
            rng.shuffle(order)
            x, y = diff_html(texts[order[0]], texts[order[1]], "d", "d")
            data[table].append({"id": item_id, "stratum": label[r["stratum"]], "secs": round(r["ms"] / 1000),
                                "audio": audio_for(r, item_id), "x": x, "y": y})
            key[table][item_id] = {"甲": order[0], "乙": order[1], "vid": r["vid"], "tid": r["tid"]}
    for i, r in enumerate(b_rows, 1):
        item_id = f"B{i:02d}"
        src, out = diff_html(r["draft"], r["body"], "del", "ins")
        reasons = [{"text": x, "gloss": REASON_GLOSS.get(x.split(" ")[0], "")} for x in r["strict"]]
        data["B"].append({"id": item_id, "stratum": label[r["stratum"]], "secs": round(r["ms"] / 1000),
                          "audio": audio_for(r, item_id), "src": src, "out": out, "reasons": reasons})
        key.setdefault("B", {})[item_id] = {"vid": r["vid"], "reasons": r["strict"]}

    changed = [r for r in pool if r["body"] != r["draft"]]
    meta = {
        "built": dt.datetime.now().strftime("%Y-%m-%d %H:%M"), "prompt": PROMPT,
        "pool": len(pool), "changed": len(changed), "strict_failed": len(failed),
        "strict_by_stratum": {label[k]: [sum(1 for r in changed if r["stratum"] == k and r["strict"]),
                                         sum(1 for r in changed if r["stratum"] == k)] for k, _ in STRATA},
    }
    data["meta"] = meta
    (key_dir / "key.json").write_text(json.dumps({"meta": meta, "key": key}, ensure_ascii=False, indent=1), encoding="utf-8")
    secret = base64.b64encode(json.dumps(key, ensure_ascii=False).encode("utf-8")).decode("ascii")[::-1]
    page = (Path(__file__).with_name("blind_eval.html").read_text(encoding="utf-8")
            .replace("__DATA__", json.dumps(data, ensure_ascii=False))
            .replace("__KEY__", json.dumps(secret))
            .replace("__STORE__", json.dumps(f"valley-blind-{key_dir.name}")))
    (out_dir / "盲评.html").write_text(page, encoding="utf-8")
    print(f"网页：{out_dir / '盲评.html'}")
    print(f"底牌：{key_dir / 'key.json'}")
    print(f"A {len(data['A'])} 条，B {len(data['B'])} 条，C {len(data['C'])} 条；"
          f"候选 {len(pool)} 条（整理改过字的 {len(changed)} 条，其中过不了严格护栏 {len(failed)} 条）")
    print("严格护栏不过 / 整理改过字：", meta["strict_by_stratum"])


def score(path: Path) -> None:
    got = json.loads(path.read_text(encoding="utf-8"))
    key_path = ROOT / "eval" / "corpus" / "blind" / got["store"].split("-")[-1] / "key.json"
    key = json.loads(key_path.read_text(encoding="utf-8"))["key"]
    ans = got["answers"]
    for table, (p, q) in (("A", ("忠实", "整理")), ("C", ("山谷", "Typeless"))):
        err, pick, done = Counter(), Counter(), 0
        for item_id, k in key[table].items():
            a = ans.get(table, {}).get(item_id) or {}
            if "pick" not in a or "err甲" not in a or "err乙" not in a:
                continue
            done += 1
            for side in ("甲", "乙"):
                err[k[side]] += a[f"err{side}"] == 1
            pick[k[a["pick"]] if a["pick"] in ("甲", "乙") else a["pick"]] += 1
        print(f"表 {table}：评了 {done}/{len(key[table])} 条；意思错 {p} {err[p]}、{q} {err[q]}；"
              f"愿意发 {p} {pick[p]}、{q} {pick[q]}、都行 {pick['都行']}、都不行 {pick['都不行']}")
        if table == "C" and done:
            willing = pick["山谷"] + pick["都行"]
            ok = err["山谷"] <= err["Typeless"] and willing * 2 >= done
            print(f"  退出线：山谷意思错 {err['山谷']} ≤ Typeless {err['Typeless']}，且愿意发山谷（含都行）{willing}/{done} ≥ 一半 → {'达标' if ok else '没达标'}")
    verdict, by_reason = Counter(), {}
    for item_id, k in key.get("B", {}).items():
        v = (ans.get("B", {}).get(item_id) or {}).get("verdict")
        if not v:
            continue
        verdict[v] += 1
        for reason in {x.split(" ")[0] for x in k["reasons"]}:
            by_reason.setdefault(reason, Counter())[v] += 1
    judged = verdict["真改错"] + verdict["误杀"]
    rate = f"{verdict['误杀'] / judged:.0%}" if judged else "—"
    print(f"表 B：真改错 {verdict['真改错']}、误杀 {verdict['误杀']}、说不准 {verdict['说不准']}；误杀率 {rate}")
    for reason, c in sorted(by_reason.items(), key=lambda kv: -sum(kv[1].values())):
        print(f"  {reason}：真改错 {c['真改错']}、误杀 {c['误杀']}、说不准 {c['说不准']}")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    b = sub.add_parser("build")
    b.add_argument("--out", type=Path, default=Path(os.environ["USERPROFILE"]) / "Desktop" / f"山谷盲评-{dt.date.today():%Y%m%d}")
    b.add_argument("--exe", type=Path, default=ROOT / "app" / "release" / "valley.exe")
    s = sub.add_parser("score")
    s.add_argument("result", type=Path)
    a = ap.parse_args()
    if a.cmd == "build":
        build(a.out, a.exe)
    else:
        score(a.result)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
