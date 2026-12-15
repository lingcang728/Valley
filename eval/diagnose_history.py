"""Agent 专用历史诊断与归因分桶脚本。

只读分析本机山谷 history.sqlite3 的双录对照与全链路诊断字段，输出 5 类归因桶
（润色改偏 / 护栏退回 / 识别差异 / 风格差异 / 基本一致）与高频错词线索。

用法：
  python -I eval/diagnose_history.py                 # 输出近 50 对双录的 Markdown 报告
  python -I eval/diagnose_history.py --limit 200     # 扩大窗口
  python -I eval/diagnose_history.py --only-issues   # 只列需关注项
  python -I eval/diagnose_history.py --json          # 输出结构化 JSON 供脚本/Agent 消费
  python -I eval/diagnose_history.py --rev abc1234   # 只看指定版本（对比改前/改后）
"""
import argparse
from collections import Counter
from contextlib import closing
from datetime import datetime
import json
import os
from pathlib import Path
import re
import sqlite3
import sys
import unicodedata

sys.path.insert(0, str(Path(__file__).resolve().parent))
from run_eval import spoken_numbers  # noqa: E402

DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
DEFAULT_DB = DATA / "history.sqlite3"
LATIN_RE = re.compile(r"[A-Za-z][A-Za-z0-9._+-]{1,31}")


def norm_chars(text: str) -> str:
    t = spoken_numbers(text).replace("两", "二")
    return "".join(c.lower() for c in unicodedata.normalize("NFKC", t) if c.isalnum())


def lcs_len(a: str, b: str, cap: int = 600) -> int:
    if not a or not b:
        return 0
    short, long_ = (a, b) if len(a) <= len(b) else (b, a)
    short, long_ = short[:cap], long_[:cap]
    prev = [0] * (len(short) + 1)
    for lc in long_:
        cur = [0] * (len(short) + 1)
        for j, sc in enumerate(short):
            cur[j + 1] = prev[j] + 1 if lc == sc else (prev[j + 1] if prev[j + 1] >= cur[j] else cur[j])
        prev = cur
    return prev[-1]


def sim_and_cov(src: str, ref: str) -> tuple[float, float]:
    a, b = norm_chars(src), norm_chars(ref)
    if not a and not b:
        return 1.0, 1.0
    if not a or not b:
        return 0.0, 0.0
    l = lcs_len(a, b)
    sim = (2.0 * l) / (min(len(a), 600) + min(len(b), 600))
    cov = l / min(len(b), 600)
    return sim, cov


def parse_meta(raw: str | None) -> dict:
    if not raw:
        return {}
    try:
        v = json.loads(raw)
        return v if isinstance(v, dict) else {}
    except json.JSONDecodeError:
        return {}


def has_guard_fallback(meta: dict) -> bool:
    if meta.get("guard_reasons"):
        return True
    chunks = meta.get("polish_chunks")
    if isinstance(chunks, list):
        return any(isinstance(c, dict) and c.get("used_fallback") for c in chunks)
    return False


def classify_pair(raw: str, draft: str, body: str, ref: str, meta: dict) -> dict:
    sim_body, cov_body = sim_and_cov(body, ref)
    base = draft or raw
    sim_base, cov_base = sim_and_cov(base, ref)
    fallback = has_guard_fallback(meta)

    if base and sim_body < 0.88 and norm_chars(base) != norm_chars(body) and (
        sim_body + 0.04 < sim_base or (sim_body <= sim_base and cov_body + 0.06 < cov_base)
    ):
        tag, label, issue = "polish_drift", "润色改偏", True
    elif fallback and sim_body < 0.88:
        tag, label, issue = "guard_fallback", "护栏退回", True
    elif sim_body >= 0.88 or (cov_body >= 0.92 and sim_body >= 0.80):
        tag, label, issue = "match", "基本一致", False
    elif cov_body >= 0.80:
        tag, label, issue = "style_diff", "风格差异", False
    else:
        tag, label, issue = "asr_gap", "识别差异", True

    return {
        "tag": tag,
        "label": label,
        "issue": issue,
        "similarity": round(sim_body, 3),
        "ref_coverage": round(cov_body, 3),
        "base_similarity": round(sim_base, 3),
        "base_coverage": round(cov_base, 3),
    }


def extract_latin_misses(pairs: list[dict]) -> list[tuple[str, int]]:
    """找出参考稿里有、山谷终稿里漏掉或写歪的英文/混合术语。"""
    missed = Counter()
    for p in pairs:
        ref_terms = {m.group(0) for m in LATIN_RE.finditer(p["reference"])}
        body_low = p["body"].lower()
        for t in ref_terms:
            tl = t.lower()
            if len(tl) >= 3 and tl not in body_low:
                missed[t] += 1
    return missed.most_common(20)


def load_report(db_path: Path, limit: int, rev_filter: str | None) -> dict:
    with closing(sqlite3.connect(db_path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        cols = {r[1] for r in db.execute("PRAGMA table_info(entries)")}
        meta_col = "e.meta_json" if "meta_json" in cols else "'' AS meta_json"

        total_pairs = db.execute("SELECT count(*) FROM pairs").fetchone()[0]
        valley_total = db.execute("SELECT count(*) FROM entries WHERE source='valley'").fetchone()[0]
        typeless_total = db.execute("SELECT count(*) FROM entries WHERE source='typeless'").fetchone()[0]
        typeless_audio = db.execute(
            "SELECT count(*) FROM entries WHERE source='typeless' AND has_audio=1"
        ).fetchone()[0]

        rows = db.execute(
            f"""SELECT e.id, e.kind, e.started, e.ms, e.raw, e.draft, e.body, {meta_col},
                       t.id AS ref_id, t.body AS reference, t.ms AS ref_ms, t.has_audio AS ref_audio
                FROM entries e
                JOIN pairs p ON p.v = e.id
                JOIN entries t ON t.id = p.t
                ORDER BY e.started DESC, e.id DESC
                LIMIT ?""",
            (limit,),
        ).fetchall()

    items = []
    buckets = Counter()
    revs = Counter()
    for r in rows:
        meta = parse_meta(r["meta_json"])
        app_rev = meta.get("app_rev") or "legacy"
        if rev_filter and app_rev != rev_filter:
            continue
        verdict = classify_pair(r["raw"], r["draft"], r["body"], r["reference"], meta)
        buckets[verdict["tag"]] += 1
        revs[app_rev] += 1
        items.append(
            {
                "id": r["id"],
                "ref_id": r["ref_id"],
                "started": r["started"],
                "time": datetime.fromtimestamp(r["started"] / 1000).strftime("%Y-%m-%d %H:%M:%S"),
                "ms": r["ms"],
                "ref_ms": r["ref_ms"],
                "ref_audio": bool(r["ref_audio"]),
                "mode": r["kind"],
                "raw": r["raw"],
                "draft": r["draft"],
                "body": r["body"],
                "reference": r["reference"],
                "meta": meta,
                "verdict": verdict,
            }
        )

    order = {"polish_drift": 0, "guard_fallback": 1, "asr_gap": 2, "style_diff": 3, "match": 4}
    items.sort(key=lambda x: (order.get(x["verdict"]["tag"], 9), x["verdict"]["similarity"]))

    avg_sim = round(sum(x["verdict"]["similarity"] for x in items) / max(1, len(items)), 3)
    avg_cov = round(sum(x["verdict"]["ref_coverage"] for x in items) / max(1, len(items)), 3)

    return {
        "db_path": str(db_path),
        "db_size_mb": round(db_path.stat().st_size / 1048576, 2),
        "totals": {
            "pairs": total_pairs,
            "analyzed": len(items),
            "valley": valley_total,
            "typeless": typeless_total,
            "typeless_with_audio": typeless_audio,
        },
        "buckets": {
            "polish_drift": buckets["polish_drift"],
            "guard_fallback": buckets["guard_fallback"],
            "asr_gap": buckets["asr_gap"],
            "style_diff": buckets["style_diff"],
            "match": buckets["match"],
        },
        "avg_similarity": avg_sim,
        "avg_ref_coverage": avg_cov,
        "by_rev": dict(revs),
        "missed_latin_terms": extract_latin_misses(items),
        "items": items,
    }


def render_markdown(report: dict, only_issues: bool) -> str:
    t = report["totals"]
    b = report["buckets"]
    lines = [
        "# 山谷 Valley · 双录诊断归因报告",
        "",
        f"- 数据库：`{report['db_path']}`（{report['db_size_mb']} MB）",
        f"- 总量：双录 **{t['pairs']}** 对（本次分析 {t['analyzed']} 对）｜山谷 {t['valley']} 条｜Typeless 存量 {t['typeless']} 条（带原音 {t['typeless_with_audio']} 条）",
        f"- 均值：字面相似 **{report['avg_similarity']*100:.1f}%**｜参考词覆盖 **{report['avg_ref_coverage']*100:.1f}%**",
        f"- 归因分布：润色改偏 **{b['polish_drift']}**｜护栏退回 **{b['guard_fallback']}**｜识别差异 **{b['asr_gap']}**｜风格差异 **{b['style_diff']}**｜基本一致 **{b['match']}**",
        f"- 代码版本分布：{report['by_rev']}",
    ]
    if report["missed_latin_terms"]:
        top = "、".join(f"`{w}`×{c}" for w, c in report["missed_latin_terms"][:12])
        lines.append(f"- 参考稿中高频未命中英文/混合词：{top}")
    lines.append("")

    for item in report["items"]:
        v = item["verdict"]
        if only_issues and not v["issue"]:
            continue
        m = item["meta"]
        lines.append(
            f"## [{v['label']}] {item['id']} · {item['time']} · {item['ms']/1000:.1f}s "
            f"(相似 {v['similarity']*100:.0f}% / 覆盖 {v['ref_coverage']*100:.0f}% / 润色前相似 {v['base_similarity']*100:.0f}%)"
        )
        if m:
            lines.append(
                f"- 现场：rev=`{m.get('app_rev', '-')}` prompt=`{m.get('prompt_ver', '-')}` "
                f"mode=`{item['mode']}` app=`{m.get('focus_app', '-')}` gain=`{m.get('gain_db', 0)}dB` "
                f"segs=`{len(m.get('segments') or [])}`"
            )
            if m.get("screen_terms"):
                lines.append(f"- 注入屏幕词：{'、'.join(m['screen_terms'])}")
            if m.get("terms_hit") or m.get("terms_candidates"):
                lines.append(
                    f"- 词典命中：{m.get('terms_hit') or []}｜音近候选：{m.get('terms_candidates') or []}"
                )
            if m.get("guard_reasons"):
                lines.append(f"- 护栏拦截：{'；'.join(m['guard_reasons'])}")
            fb_outs = [c.get("model_out", "") for c in (m.get("polish_chunks") or []) if c.get("used_fallback") and c.get("model_out")]
            if fb_outs:
                lines.append(f"- 退回前模型输出：{''.join(fb_outs)}")
        if item["raw"]:
            lines.append(f"- 原始识别：{item['raw']}")
        if item["draft"] and item["draft"] != item["raw"]:
            lines.append(f"- 词典稿：{item['draft']}")
        lines.append(f"- 山谷终稿：{item['body']}")
        lines.append(f"- Typeless 参考：{item['reference']}")
        lines.append("")
    return "\n".join(lines)


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", type=Path, default=DEFAULT_DB)
    parser.add_argument("--limit", type=int, default=50)
    parser.add_argument("--rev", type=str, default=None)
    parser.add_argument("--only-issues", action="store_true")
    parser.add_argument("--json", action="store_true", dest="as_json")
    parser.add_argument("--out", type=Path, default=None)
    args = parser.parse_args()

    report = load_report(args.db, args.limit, args.rev)
    output = (
        json.dumps(report, ensure_ascii=False, indent=2)
        if args.as_json
        else render_markdown(report, args.only_issues)
    )
    if args.out:
        args.out.parent.mkdir(parents=True, exist_ok=True)
        args.out.write_text(output, encoding="utf-8")
        print(f"Wrote {args.out}")
    else:
        print(output)


if __name__ == "__main__":
    main()
