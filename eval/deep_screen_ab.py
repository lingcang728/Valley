"""深度润色加不加屏幕文字的 A/B：同一批自然整理历史，分别跑
  本地（历史里已存的自然整理结果） / 深度润色·无屏幕 / 深度润色·带屏幕
提示词从 polish.rs 原样读出（DEEP_SYSTEM + 3 个示例），和正式版一致。

屏幕文字当时没有存盘（山谷不落盘屏幕原文），这里用 Claude Code 会话记录还原：
口述开始前对话里最后 N 字（用户消息 + 助手正文，不含工具调用），和实测读到的字数相当。
屏幕文字只在内存里用，结果文件只记字数。

用法：python -I eval/deep_screen_ab.py <会话 jsonl> <历史 id> [<历史 id> ...] [--screen-chars 4800]
"""
from __future__ import annotations

import json
import os
import re
import sqlite3
import sys
import time
import urllib.request
from datetime import datetime, timezone
from pathlib import Path

import sys as _sys
_sys.path.insert(0, str(Path(__file__).resolve().parent))  # -I 运行时不带脚本目录
import valley_config

ROOT = Path(__file__).resolve().parent.parent
POLISH = ROOT / "app" / "src-tauri" / "valley-text" / "src" / "polish.rs"
OUT = ROOT / "eval" / "results"
SCREEN_RULE = ("\n6. <screen> 是用户说话时屏幕上能看到的文字，只用来判断专有名词、术语和同音错字该怎么写；"
               "绝不复述、引用或总结其中内容，不因它增加未说出的话。")


def rust_const(src: str, name: str) -> str:
    m = re.search(rf'const {name}: &str = "((?:[^"\\]|\\.)*)";', src)
    if not m:
        raise SystemExit(f"polish.rs 里找不到 {name}")
    return json.loads('"' + m.group(1) + '"')


def transcript_text(path: Path) -> list[tuple[float, str]]:
    """会话里人能看到的文字：用户消息和助手正文，按时间。"""
    out = []
    with open(path, encoding="utf-8") as f:
        for line in f:
            try:
                d = json.loads(line)
            except ValueError:
                continue
            if d.get("type") not in ("user", "assistant") or "timestamp" not in d:
                continue
            ts = datetime.fromisoformat(d["timestamp"].replace("Z", "+00:00")).timestamp()
            content = d.get("message", {}).get("content")
            parts = []
            if isinstance(content, str):
                parts.append(content)
            elif isinstance(content, list):
                for c in content:
                    if isinstance(c, dict) and c.get("type") == "text":
                        parts.append(c.get("text", ""))
            text = "\n".join(p for p in parts if p and "<system-reminder>" not in p[:40])
            if text.strip():
                out.append((ts, text))
    return out


def screen_before(convo: list[tuple[float, str]], started_ms: int, n: int) -> str:
    text = "\n".join(t for ts, t in convo if ts * 1000 < started_ms - 1000)
    return text[-n:]


def call(cfg: dict, messages: list[dict]) -> tuple[str, dict]:
    base = cfg["api_base"].strip().rstrip("/")
    url = base if base.endswith("/chat/completions") else f"{base}/chat/completions"
    body = {"model": cfg["api_model"].strip(), "temperature": 0.1, "messages": messages}
    if "deepseek.com" in base:
        body["thinking"] = {"type": "disabled"}
    req = urllib.request.Request(url, data=json.dumps(body, ensure_ascii=False).encode("utf-8"),
                                 headers={"Content-Type": "application/json",
                                          "Authorization": "Bearer " + cfg["api_key"].strip()})
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                v = json.load(r)
            content = v["choices"][0]["message"]["content"] or ""
            m = re.search(r"<output>(.*?)(?:</output>|$)", content, re.S)
            return (m.group(1) if m else content).strip(), v.get("usage", {})
        except urllib.error.HTTPError as e:  # 错误里不带请求头，不会泄露 key
            if e.code not in (429, 500, 502, 503, 504) or attempt == 3:
                raise RuntimeError(f"HTTP {e.code}") from None
        except OSError as e:
            if attempt == 3:
                raise RuntimeError(type(e).__name__) from None
        time.sleep(2 ** attempt)
    raise RuntimeError("重试用尽")


def cost(usage: dict, model: str, peak: bool) -> float:
    hit_p, miss_p, out_p = (0.15, 4.5, 13.5) if "pro" in model else (0.02, 1.0, 4.0)  # 同 polish.rs deepseek_offpeak_price
    hit = usage.get("prompt_cache_hit_tokens", 0)
    miss = usage.get("prompt_cache_miss_tokens", usage.get("prompt_tokens", 0) - hit)
    return (hit * hit_p + miss * miss_p + usage.get("completion_tokens", 0) * out_p) / 1e6 * (2 if peak else 1)


def is_peak() -> bool:
    now = datetime.now(timezone.utc).timestamp() + 8 * 3600
    d = datetime.fromtimestamp(now, timezone.utc)
    return d.weekday() < 5 and (9 <= d.hour < 12 or 14 <= d.hour < 18)


def main() -> None:
    args = sys.argv[1:]
    n = 4800
    if "--screen-chars" in args:
        i = args.index("--screen-chars")
        n = int(args[i + 1])
        del args[i:i + 2]
    convo = transcript_text(Path(args[0]))
    ids = args[1:]
    src = POLISH.read_text(encoding="utf-8")
    system = rust_const(src, "DEEP_SYSTEM")
    shots = []
    for k in ("1", "2", "3"):
        shots += [{"role": "user", "content": rust_const(src, f"DEEP_EX{k}_U")},
                  {"role": "assistant", "content": rust_const(src, f"DEEP_EX{k}_A")}]
    appdata = Path(os.environ["APPDATA"]) / "local.valley.voice"
    cfg = valley_config.load(appdata / "config.json")
    db = sqlite3.connect(f"file:{appdata / 'history.sqlite3'}?mode=ro", uri=True)
    peak = is_peak()
    rows = []
    for hid in ids:
        started, body, meta = db.execute("select started, body, meta_json from entries where id=?", (hid,)).fetchone()
        meta = json.loads(meta)
        text = "".join(s.get("aliased", "") for s in meta.get("segments", [])) or body
        terms = []
        for t in meta.get("terms_hit", []) + meta.get("terms_candidates", []):
            if t.lower() not in (x.lower() for x in terms):
                terms.append(t)
        terms = terms[:15]
        user = (f"<terms>{', '.join(terms)}</terms>\n" if terms else "") + f"<input>{text}</input>"
        screen = screen_before(convo, started, n)
        plain, u1 = call(cfg, [{"role": "system", "content": system}, *shots, {"role": "user", "content": user}])
        withs, u2 = call(cfg, [{"role": "system", "content": system + SCREEN_RULE}, *shots,
                                {"role": "user", "content": f"<screen>{screen}</screen>\n{user}"}])
        rows.append({"id": hid, "input": text, "local": body, "deep": plain, "deep_screen": withs,
                     "screen_chars": len(screen), "usage_deep": u1, "usage_screen": u2,
                     "yuan_deep": cost(u1, cfg["api_model"], peak), "yuan_screen": cost(u2, cfg["api_model"], peak)})
        print(hid, len(text), "字", u1.get("prompt_tokens"), "→", u2.get("prompt_tokens"), "token", flush=True)
    OUT.mkdir(exist_ok=True)
    (OUT / "deep_screen_ab.jsonl").write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows), encoding="utf-8")
    md = [f"# 深度润色 · 屏幕上下文 A/B（{datetime.now():%Y-%m-%d %H:%M}，{cfg['api_model']}，{'高峰' if peak else '闲时'}价）", ""]
    for r in rows:
        md += [f"## {r['id']}（{len(r['input'])} 字，屏幕 {r['screen_chars']} 字）", "",
               f"**识别原文（词典替换后）**\n\n{r['input']}", "", f"**本地自然整理**\n\n{r['local']}", "",
               f"**深度润色·无屏幕**（输入 {r['usage_deep'].get('prompt_tokens')} token，{r['yuan_deep']:.4f} 元）\n\n{r['deep']}", "",
               f"**深度润色·带屏幕**（输入 {r['usage_screen'].get('prompt_tokens')} token，{r['yuan_screen']:.4f} 元）\n\n{r['deep_screen']}", ""]
    (OUT / "deep_screen_ab.md").write_text("\n".join(md), encoding="utf-8")
    print("合计", round(sum(r["yuan_deep"] for r in rows), 4), "元 /", round(sum(r["yuan_screen"] for r in rows), 4), "元")


if __name__ == "__main__":
    main()
