"""长口述整理的新旧对照：从历史库取和 Typeless 同录的长口述，用两份 polish.rs 里的提示词各整理一遍。

用法（只读历史库，要联网，约 0.003 元/段/版本）：
  python -I eval/long_ab.py run --rs app/src-tauri/valley-text/src/polish.rs --name v8 [--split dev|test|all]
  git show <rev>:app/src-tauri/valley-text/src/polish.rs > old.rs，再 run --rs old.rs --name v7
  python -I eval/long_ab.py judge --name v8     # 让模型逐条核对漏掉、编造、否定反转（只是初筛，要人看）
  python -I eval/long_ab.py report v7 v8
  python -I eval/long_ab.py blind v7 v8         # 生成盲选页，选完揭晓；加 --typeless 一起比
                                                    # 选过的段落记在 picks-*.txt，下一轮自动避开

历史库不存屏幕原文，所以两版都不带 <screen>。结果写进 eval/results/long_ab/（不进 git）。
"""
from __future__ import annotations

import argparse
import json
import os
import random
import re
import sqlite3
import statistics as st
import sys
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import sys as _sys
_sys.path.insert(0, str(Path(__file__).resolve().parent))  # -I 运行时不带脚本目录
import valley_config

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
OUT = ROOT / "eval/results/long_ab"
LONG_MIN = 180
DEV = 20


def pairs() -> list[dict]:
    db = sqlite3.connect(f"file:{(DATA / 'history.sqlite3').as_posix()}?mode=ro", uri=True)
    v_rows = db.execute("SELECT id,started,ms,body,raw,draft,meta_json FROM entries WHERE source='valley' AND kind='deep' ORDER BY started").fetchall()
    t_rows = db.execute("SELECT started,ms,body FROM entries WHERE source='typeless' AND started>? ORDER BY started", (v_rows[0][1] - 10_000,)).fetchall()
    out = []
    for vid, started, ms, body, raw, draft, meta in v_rows:
        near = [t for t in t_rows if abs(t[0] - started) < 4000 and abs(t[1] - ms) < max(3000, ms * 0.1)]
        m = json.loads(meta or "{}")
        chunk = (m.get("polish_chunks") or [{}])[0]
        text = chunk.get("input") or draft or raw
        if near and len(text) >= LONG_MIN:
            ref = min(near, key=lambda t: abs(t[0] - started))[2]
            terms = list(dict.fromkeys((m.get("terms_hit") or []) + (m.get("terms_candidates") or [])))[:15]
            out.append({"id": vid, "ms": ms, "input": text, "ref": ref, "old": body, "ver": m.get("prompt_ver"), "terms": terms})
    out.sort(key=lambda r: r["id"][::-1])  # 按编号尾数打散，dev/test 都覆盖各个日期和长度
    return out


def pick(split: str) -> list[dict]:
    rows = pairs()
    return {"dev": rows[:DEV], "test": rows[DEV:], "all": rows}[split]


def consts(rs: Path) -> dict[str, str]:
    src = rs.read_text(encoding="utf-8")
    return {m[1]: json.loads(m[2], strict=False) for m in re.finditer(r'const (DEEP_\w+): &str = ("(?:[^"\\]|\\.)*");', src)}


def pinyin_hint(text: str) -> str:
    from pypinyin import lazy_pinyin

    text = text[:600]
    return re.sub(r"\s+", " ", " ".join(lazy_pinyin(text, errors=lambda s: s))).strip()


def messages(c: dict[str, str], row: dict) -> list[dict]:
    parts = [f"<terms>{', '.join(row['terms'])}</terms>"] if row["terms"] else []
    parts.append(f"<pinyin>{pinyin_hint(row['input'])}</pinyin>")
    msgs = [{"role": "system", "content": c["DEEP_SYSTEM"]}]
    names = ["DEEP_EX1", "DEEP_EX2", "DEEP_EX3", "DEEP_EX4"]
    if "DEEP_LONG_RULE" in c:
        names.append("DEEP_LONG_EX")
        parts.append(c["DEEP_LONG_RULE"])
    for n in names:
        user = c[n + "_U"]
        if n == "DEEP_LONG_EX":
            user = f"{c['DEEP_LONG_RULE']}\n{user}"
        msgs += [{"role": "user", "content": user}, {"role": "assistant", "content": c[n + "_A"]}]
    parts.append(f"<input>{row['input']}</input>")
    return msgs + [{"role": "user", "content": "\n".join(parts)}]


def chat(msgs: list[dict], as_json: bool = False) -> tuple[str, dict, int]:
    cfg = valley_config.load(DATA / "config.json")
    body = {"model": cfg.get("api_model") or "deepseek-flash", "temperature": 0, "messages": msgs, "thinking": {"type": "disabled"}}
    if as_json:
        body["response_format"] = {"type": "json_object"}
    base = (cfg.get("api_base") or "https://api.deepseek.com").rstrip("/")
    req = urllib.request.Request(base + "/chat/completions", json.dumps(body).encode(), {"Content-Type": "application/json", "Authorization": "Bearer " + cfg["api_key"]})
    for attempt in range(5):
        t0 = time.perf_counter()
        try:
            r = json.load(urllib.request.urlopen(req, timeout=60))
            return r["choices"][0]["message"]["content"], r["usage"], round((time.perf_counter() - t0) * 1000)
        except Exception:
            if attempt == 4:
                raise
            time.sleep(1)
    raise AssertionError


def load(name: str) -> dict[str, dict]:
    p = OUT / f"{name}.jsonl"
    return {r["id"]: r for r in map(json.loads, p.read_text(encoding="utf-8").splitlines())} if p.exists() else {}


def save(name: str, rows: dict[str, dict]) -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / f"{name}.jsonl").write_text("".join(json.dumps(r, ensure_ascii=False) + "\n" for r in rows.values()), encoding="utf-8")


def run(rs: Path, name: str, split: str) -> None:
    c = consts(rs)

    def one(row: dict) -> dict:
        raw, usage, ms = chat(messages(c, row))
        m = re.search(r"<output>(.*?)(?:</output>|$)", raw, re.S)
        return {**row, "out": (m[1] if m else raw).strip(), "tokens": usage["completion_tokens"], "api_ms": ms}

    done = load(name)
    with ThreadPoolExecutor(6) as ex:
        for r in ex.map(one, pick(split)):
            done[r["id"]] = r
    save(name, done)
    print(f"{name}: {len(done)} 段")


JUDGE = """你是严格的校对员，专找整理稿改变意思的地方。给你一段口述的识别原文和一份整理稿，按顺序做：
第一步，把原文里每个具体的要求、问题、事实、条件、数字、名称、否定（不要/别/没有/不是）逐条列进 points，写出整理稿里对应的那句；找不到就写「无」。
第二步，把整理稿里每句话反过来找原文依据，找不到依据的放进 added。
口头禅、重复说、放弃的半句、感叹不算要点；同音错字的合理纠正、换个说法但意思一样，不算改变。
只输出 JSON：{"points":[["原文要点","整理稿对应"]],"omitted":["完全漏掉的要点"],"added":["原文没有的具体内容"],"flipped":["否定、方向或对象被写反的地方"]}"""


def judge(name: str) -> None:
    rows = load(name)

    def one(r: dict) -> dict:
        raw, _, _ = chat([{"role": "system", "content": JUDGE}, {"role": "user", "content": f"【识别原文】\n{r['input']}\n\n【整理稿】\n{r['out']}"}], as_json=True)
        return {**r, "judge": json.loads(raw)}

    try:
        with ThreadPoolExecutor(16) as ex:
            for r in ex.map(one, [r for r in rows.values() if "points" not in r.get("judge", {})]):
                rows[r["id"]] = r
    finally:
        save(name, rows)  # 中途断网也留住已核对的，重跑只补没核对的


FILLER = re.compile(r"然后|就是|好吧|对吧|的话|怎么说呢")
ITEM = re.compile(r"^\s*(?:\d+[.、]|[-•*] )", re.M)


def misheard(row: dict) -> list[tuple[str, str]]:
    """识别原文和 Typeless 稿之间读音相近、写法不同的短片段，当作「听错的词」。只适合比相对好坏：Typeless 自己也会改错。"""
    from difflib import SequenceMatcher

    from pypinyin import lazy_pinyin

    a, b = row["input"], row["ref"]
    out = []
    for op, i, j, k, l in SequenceMatcher(None, a, b, autojunk=False).get_opcodes():
        if op != "replace" or not (1 <= j - i <= 8 and 1 <= l - k <= 8):
            continue
        # 单字差异带上左边一个相同的字，才能在整理稿里唯一找到。
        if min(j - i, l - k) == 1 and i and k and a[i - 1].isalnum():
            i, k = i - 1, k - 1
        w, r = a[i:j].strip(), b[k:l].strip()
        if not re.fullmatch(r"[\w ]{2,}", w) or not re.fullmatch(r"[\w ]{2,}", r) or re.search(r"\d", w + r) or w.lower() == r.lower():
            continue
        x, y = ("".join(lazy_pinyin(t)).lower().replace(" ", "") for t in (w, r))
        if SequenceMatcher(None, x, y).ratio() >= 0.7:
            out.append((w, r))
    return out


def fixed(row: dict, w: str, r: str) -> bool:
    n = lambda s, t: s.lower().count(t.lower())
    return n(row["out"], r) > n(row["input"], r) or (n(row["out"], r) > 0 and n(row["out"], w) == 0)


def report(names: list[str]) -> None:
    data = {n: load(n) for n in names}
    ids = sorted(set.intersection(*(set(d) for d in data.values())))
    base = data[names[0]]
    data = {**{n: {i: data[n][i] for i in ids} for n in names}, "Typeless": {i: {**base[i], "out": base[i]["ref"]} for i in ids}}
    print(f"共同 {len(ids)} 段")
    for n, d in data.items():
        rs = list(d.values())
        n_words = lambda s: set(re.findall(r"[A-Za-z][A-Za-z0-9.\-]{2,}|\d+(?:\.\d+)?", s.lower()))
        keep = [len(n_words(r["input"]) & n_words(r["out"])) / len(n_words(r["input"])) for r in rs if n_words(r["input"])]
        line = [f"{n:9}", f"长度/原文 {st.mean(len(r['out']) / len(r['input']) for r in rs):.2f}",
                f"口头词/百字 {sum(len(FILLER.findall(r['out'])) for r in rs) / sum(len(r['out']) for r in rs) * 100:.2f}",
                f"分点 {sum(len(ITEM.findall(r['out'])) >= 2 for r in rs)}", f"英文数字保留 {st.mean(keep):.2f}"]
        hits = [fixed(r, *m) for r in rs for m in misheard(r)]
        line.append(f"听错的词改对 {sum(hits)}/{len(hits)}")
        if "tokens" in rs[0] and n != "Typeless":
            line.append(f"输出 token 中位 {st.median(r['tokens'] for r in rs):.0f}  请求中位 {st.median(r['api_ms'] for r in rs):.0f} ms  p90 {st.quantiles([r['api_ms'] for r in rs], n=10)[-1]:.0f} ms")
        if all("judge" in r for r in rs) and n != "Typeless":
            line.append("  ".join(f"{k} {sum(len(r['judge'].get(k) or []) for r in rs)}" for k in ("omitted", "added", "flipped")))
        print(" | ".join(line))


PAGE = """<!doctype html><html lang="zh-CN"><meta charset="utf-8"><title>长口述盲选</title>
<meta name="viewport" content="width=device-width,initial-scale=1"><style>
:root{color-scheme:light dark;--bg:#f3f6f4;--card:#fff;--ink:#1d2422;--sub:#65706c;--line:#dde4e0;--brand:#2c7a5f}
@media(prefers-color-scheme:dark){:root{--bg:#171a1c;--card:#1e2226;--ink:#e6eae8;--sub:#97a19d;--line:#30363b;--brand:#57a688}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.7 "Segoe UI Variable","Microsoft YaHei UI",sans-serif}
main{max-width:1500px;margin:auto;padding:24px}header{display:flex;align-items:center;gap:16px;margin-bottom:12px}h1{font-size:20px;margin:0}
header span{color:var(--sub)}details{margin:0 0 16px;color:var(--sub)}summary{cursor:pointer}details p{max-width:90ch}
.g{display:grid;grid-template-columns:repeat(auto-fit,minmax(340px,1fr));gap:16px;align-items:start}
.c{background:var(--card);border:1px solid var(--line);border-radius:16px;padding:18px;display:flex;flex-direction:column;gap:14px}
.t{white-space:pre-wrap;overflow-wrap:anywhere}button{font:inherit;border:1px solid var(--line);background:var(--card);color:var(--ink);border-radius:999px;padding:7px 18px;cursor:pointer}
button:hover,button:focus-visible{border-color:var(--brand);outline:none}.pick{background:var(--brand);border-color:var(--brand);color:#fff}
footer{display:flex;gap:12px;margin-top:18px}table{border-collapse:collapse;margin:16px 0}td,th{padding:8px 18px;border-bottom:1px solid var(--line);text-align:left}</style>
<main id="m"></main><script>
const D=/*DATA*/,K='valley-long-blind-/*KEY*/';let P=JSON.parse(localStorage.getItem(K)||'[]');
const m=document.getElementById('m'),el=(t,x,c)=>{const e=document.createElement(t);if(x!=null)e.textContent=x;if(c)e.className=c;return e};
const choose=v=>{P.push(v);localStorage.setItem(K,JSON.stringify(P));draw();scrollTo(0,0)};
function draw(){m.replaceChildren();const i=P.length;const h=el('header');h.append(el('h1','长口述盲选'));m.append(h);
 if(i>=D.length)return done();const d=D[i];h.append(el('span',`第 ${i+1} / ${D.length} 段 · 录音 ${d.s} 秒 · 选你最愿意直接发出去的一份`));
 const q=el('details');q.append(el('summary','看识别原文'),el('p',d.input));m.append(q);const g=el('div',null,'g');
 d.o.forEach((o,k)=>{const c=el('div',null,'c');const b=el('button','选 '+'ABC'[k],'pick');b.onclick=()=>choose(o.n);c.append(b,el('div',o.t,'t'));g.append(c)});m.append(g);
 const f=el('footer');const t=el('button','都差不多');t.onclick=()=>choose('平');f.append(t);if(i){const u=el('button','退回上一段');u.onclick=()=>{P.pop();localStorage.setItem(K,JSON.stringify(P));draw()};f.append(u)}m.append(f)}
function done(){const n={};P.forEach(p=>n[p]=(n[p]||0)+1);const t=el('table');Object.entries(n).sort((a,b)=>b[1]-a[1]).forEach(([k,v])=>{const r=el('tr');r.append(el('td',k),el('td',v+' 次'));t.append(r)});
 m.append(el('p','选完了，结果如下。'),t);const f=el('footer');const c=el('button','复制结果','pick');c.onclick=async()=>{await navigator.clipboard.writeText(P.map((p,i)=>D[i].id+' '+p).join('\\n'));c.textContent='已复制'};
 const r=el('button','重新选');r.onclick=()=>{P=[];localStorage.removeItem(K);draw()};f.append(c,r);m.append(f)}
draw()</script></html>"""


def blind(old: str, new: str, typeless: bool, count: int = 12) -> None:
    a, b = load(old), load(new)
    rng = random.Random(20261223)
    seen = {line.split()[0] for f in OUT.glob("picks-*.txt") for line in f.read_text(encoding="utf-8").splitlines() if line.strip()}
    from difflib import SequenceMatcher

    differs = lambda i, t: SequenceMatcher(None, a[i]["out"], t, autojunk=False).ratio() < 0.93  # 几乎一样的比不出好坏
    rows = sorted((r for i, r in b.items() if i in a and i not in seen and differs(i, r["out"])), key=lambda r: r["ms"])
    step = len(rows) / count
    items = []
    for k in range(count):  # 按时长均分，每档随机取一段
        r = rng.choice(rows[int(k * step):int((k + 1) * step)])
        opts = [{"n": "山谷旧版", "t": a[r["id"]]["out"]}, {"n": "山谷新版", "t": r["out"]}]
        if typeless:
            opts.append({"n": "Typeless", "t": r["ref"]})
        rng.shuffle(opts)
        items.append({"id": r["id"], "s": r["ms"] // 1000, "input": r["input"], "o": opts})
    rng.shuffle(items)
    data = json.dumps(items, ensure_ascii=False).replace("</", "<\\/")
    page = OUT / "blind.html"
    page.write_text(PAGE.replace("/*DATA*/", data).replace("/*KEY*/", f"{old}-{new}"), encoding="utf-8")
    print(page)


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("run")
    p.add_argument("--rs", type=Path, required=True)
    p.add_argument("--name", required=True)
    p.add_argument("--split", choices=["dev", "test", "all"], default="dev")
    sub.add_parser("judge").add_argument("--name", required=True)
    sub.add_parser("report").add_argument("names", nargs="+")
    p = sub.add_parser("blind")
    p.add_argument("old")
    p.add_argument("new")
    p.add_argument("--typeless", action="store_true")
    a = ap.parse_args()
    if a.cmd == "run":
        run(a.rs, a.name, a.split)
    elif a.cmd == "judge":
        judge(a.name)
    elif a.cmd == "blind":
        blind(a.old, a.new, a.typeless)
    else:
        report(a.names)


if __name__ == "__main__":
    main()
