"""边说边整理的对照：前半段在说话时就整理好，停麦后只整理最后一小段，再和整段重整比。

用法（和 long_ab.py 同一批长口述，要联网）：
  python -I eval/inc_ab.py run [--split dev|test|all] [--tail 90]   # 结果存成 long_ab 的 inc，整段的存成 whole
  python -I eval/long_ab.py report whole inc
  python -I eval/inc_ab.py fixes                                     # 哪些末句会判成在改前文
"""
from __future__ import annotations

import argparse
import re
import statistics as st
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
import long_ab as L

RS = L.ROOT / "app/src-tauri/valley-text/src/polish.rs"


def cut(text: str, tail: int) -> tuple[str, str]:
    """从末尾往前 tail 字附近找一个标点切开。"""
    at = [m.end() for m in re.finditer(r"[，。？！；,?!;]", text) if m.end() < len(text) - 12]
    if not at:
        return text, ""
    i = min(at, key=lambda p: abs(len(text) - tail - p))
    return text[:i], text[i:]


def tail_msgs(c: dict, row: dict, done: str, tail: str) -> list[dict]:
    msgs = L.messages(c, {**row, "input": tail})
    last = msgs[-1]["content"]
    msgs[-1] = {"role": "user", "content": f"<done>{done}</done>\n{c['DEEP_TAIL_RULE']}\n{last}"}
    return msgs


# 末段像在更正、撤回前面的话：前文要跟着改，只能整段重整。和 polish.rs 的 looks_back 保持一致。
BACK = re.compile(r"(说|讲|搞|记|弄|写|念)错|不对|不是这|改成|改到|改为|换成|换到|改回|不改|不要了|不用了|不做了|不需要了|先不|取消|撤回|撤销|收回|删掉|删除|去掉|更正|纠正|应该是|而不是|刚才|刚刚|刚说|前面|上面|之前说|第.{1,2}[点条个]|算了|总之|综上|整体")


def join(done: str, raw: str) -> str:
    out = re.search(r"<output>(.*?)(?:</output>|$)", raw, re.S)
    out = out[1] if out else raw
    lead = "\n\n" if out.startswith("\n\n") else "\n" if out.startswith("\n") or re.match(r"\d+\. ", out) else ""
    return (done.rstrip() + lead + out.strip()).strip()


def body(raw: str) -> str:
    m = re.search(r"<output>(.*?)(?:</output>|$)", raw, re.S)
    return (m[1] if m else raw).strip()


def one(c: dict, row: dict, tail: int) -> tuple[dict, dict]:
    head, rest = cut(row["input"], tail)
    raw, u, ms = L.chat(L.messages(c, row))
    whole = {**row, "out": body(raw), "tokens": u["completion_tokens"], "api_ms": ms}
    raw, _, _ = L.chat(L.messages(c, {**row, "input": head}))
    done = body(raw)
    raw, u, ms = L.chat(tail_msgs(c, row, done, rest))
    if BACK.search(rest):
        return whole, {**whole, "back": True}
    return whole, {**row, "out": join(done, raw), "tokens": u["completion_tokens"], "api_ms": ms, "back": False}


CASES = [
    ("设置页面要重新做一下。", "哦对了，我刚刚说错了，是设备页面，设置页面先不要动。", True),
    ("约周三下午三点开会。", "不对，周三不行，改成周四吧，时间不变。", True),
    ("预算先按八千块来。", "预算我刚才讲错了，是一万八。", True),
    ("第二点导出要支持表格。", "第二点不要了，导出先不做。", True),
    ("超时设成三十秒。", "不过超时还是短一点，十五秒。", False),  # 没有信号词，已知会漏
    ("可以先上线试试。", "另外文档也补一下，不要只写中文。", False),
]


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    p = sub.add_parser("run")
    p.add_argument("--split", choices=["dev", "test", "all"], default="dev")
    p.add_argument("--tail", type=int, default=90)
    sub.add_parser("fixes")
    a = ap.parse_args()
    c = L.consts(RS)
    if a.cmd == "run":
        whole, inc = L.load("whole"), L.load("inc")
        with ThreadPoolExecutor(16) as ex:
            for w, i in ex.map(lambda r: one(c, r, a.tail), L.pick(a.split)):
                whole[w["id"]], inc[i["id"]] = w, i
        L.save("whole", whole), L.save("inc", inc)
        print(len(inc), "段，其中末段回头改前文、照旧整段重整", sum(r.get("back", False) for r in inc.values()))
        for lo, hi in [(180, 300), (300, 600), (600, 9999)]:
            ids = [i for i in inc if lo <= len(inc[i]["input"]) < hi]
            if ids:
                print(f"{lo}-{hi} 字 {len(ids)} 段：整段 {st.median(whole[i]['api_ms'] for i in ids):.0f} ms → 只整理末段 {st.median(inc[i]['api_ms'] for i in ids):.0f} ms")
    else:
        for head, tail, want in CASES:
            print("对" if bool(BACK.search(tail)) == want else "错", tail)


if __name__ == "__main__":
    main()
