"""第①层原型：个人用词表 + 拼音索引 → 同音误听提示（「专写→转写」）。

思路：识别稿里的中文词，在本人 Typeless 历史里几乎从没出现过，而拼音相同的另一个写法出现很多次，
就把「误写→常用写法」作为提示交给本地整理模型（模型和护栏决定改不改）。

只读：history.sqlite3 里 source='typeless' 的正文；bench_ls200 的 200 条从词表里剔除，避免评测泄漏。
用法：python -I vocab_hints.py eval        # 在 bench_ls200 上统计提示准确率
"""
from __future__ import annotations

import collections
import json
import os
import re
import sqlite3
import sys
from pathlib import Path

from pypinyin import Style, lazy_pinyin

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import local_loop as ll  # noqa: E402

DB = Path(os.path.expandvars(r"%APPDATA%\local.valley.voice\history.sqlite3"))
BENCH = Path(__file__).resolve().parent / "corpus" / "bench_ls200"
HAN = re.compile(r"[\u4e00-\u9fff]+")
MIN_RIGHT = 5      # 正确写法至少在历史里出现这么多次
MAX_WRONG = 0      # 误写在历史里最多出现这么多次
NS = (2, 3, 4)


def char_py(ch: str) -> str:
    return lazy_pinyin(ch, style=Style.NORMAL)[0]


LM_N = 4          # 字级语言模型最长看 4 个字
NUM = set("零一二三四五六七八九十百千万两几")
STYLE = [set("的得地"), set("他她它"), set("吗嘛么"), set("在再"), set("做作"), set("那哪")]


def trivial(wrong: str, right: str) -> bool:
    """中文数字（九十/就是）和只差的得地、他她它这类写法习惯的，不当误听提示。"""
    if NUM & set(wrong) or NUM & set(right):
        return True
    diff = [(a, b) for a, b in zip(wrong, right) if a != b]
    return all(any(a in g and b in g for g in STYLE) for a, b in diff)


MARGIN = 4.0      # 换成常用写法后，上下文的对数概率至少要高这么多（约 55 倍）


class Vocab:
    def __init__(self, texts: list[str]):
        self.count: collections.Counter[str] = collections.Counter()
        self.lm: collections.Counter[str] = collections.Counter()
        self.chars = 0
        for t in texts:
            for run in HAN.findall(t):
                self.chars += len(run)
                for n in range(1, LM_N + 1):
                    for i in range(len(run) - n + 1):
                        self.lm[run[i:i + n]] += 1
                for n in NS:
                    for i in range(len(run) - n + 1):
                        self.count[run[i:i + n]] += 1
        self._py: dict[str, str] = {}
        self.by_key: dict[str, tuple[str, int]] = {}
        for w, c in self.count.items():
            if c < MIN_RIGHT:
                continue
            k = self.key(w)
            if k not in self.by_key or c > self.by_key[k][1]:
                self.by_key[k] = (w, c)

    def key(self, w: str) -> str:
        out = []
        for ch in w:
            if ch not in self._py:
                self._py[ch] = char_py(ch)
            out.append(self._py[ch])
        return " ".join(out)

    def logp(self, s: str) -> float:
        """stupid backoff 字级语言模型：本人历史里这串字有多“像我会说的话”。"""
        import math
        total = 0.0
        for i in range(len(s)):
            back = 0.0
            for n in range(min(LM_N, i + 1), 0, -1):
                g, h = s[i - n + 1:i + 1], s[i - n + 1:i]
                c = self.lm.get(g, 0)
                if c:
                    denom = self.lm.get(h, 0) if h else self.chars
                    total += back + math.log(c / max(denom, 1))
                    break
                back += math.log(0.4)
            else:
                total += back + math.log(0.5 / self.chars)
        return total

    def better(self, run: str, i: int, n: int, right: str) -> float:
        lo, hi = max(0, i - 3), min(len(run), i + n + 3)
        old = run[lo:hi]
        new = run[lo:i] + right + run[i + n:hi]
        return self.logp(new) - self.logp(old)

    def hints(self, text: str, limit: int = 6) -> list[tuple[str, str, int]]:
        found: list[tuple[str, str, int]] = []
        taken: list[tuple[int, int]] = []
        for run_m in HAN.finditer(text):
            run, base = run_m.group(0), run_m.start()
            for n in sorted(NS, reverse=True):          # 先长后短，长词更可靠
                for i in range(len(run) - n + 1):
                    w = run[i:i + n]
                    s, e = base + i, base + i + n
                    if any(s < b and a < e for a, b in taken):
                        continue
                    if self.count.get(w, 0) > MAX_WRONG:
                        continue
                    hit = self.by_key.get(self.key(w))
                    if not hit or hit[0] == w or trivial(w, hit[0]) or self.better(run, i, n, hit[0]) < MARGIN:
                        continue
                    found.append((w, hit[0], hit[1]))
                    taken.append((s, e))
        found.sort(key=lambda x: -x[2])
        return found[:limit]


def load_vocab(exclude: set[str]) -> Vocab:
    db = sqlite3.connect(f"file:{DB}?mode=ro", uri=True)
    texts = [b for i, b in db.execute("SELECT id, body FROM entries WHERE source='typeless' AND body<>''") if i not in exclude]
    return Vocab(texts)


def cmd_eval() -> None:
    held = {json.loads(l)["id"] for l in (BENCH / "manifest.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()}
    vocab = load_vocab(held)
    rows = [json.loads(l) for l in (BENCH / "polish_v2-0shot-s100.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    tally = collections.Counter()
    samples = collections.defaultdict(list)
    for r in rows:
        ref = ll.core_text(r["reference"])
        for wrong, right, c in vocab.hints(r["draft"]):
            if right in ref and wrong not in ref:
                k = "对"      # 参考稿里是正确写法，识别稿是误写
            elif wrong in ref:
                k = "错"      # 参考稿里就是这个“误写”，提示会把对的改错
            else:
                k = "无关"    # 两个都不在参考稿里（多半参考稿改写了这句）
            tally[k] += 1
            if len(samples[k]) < 14:
                samples[k].append(f"{wrong}→{right}({c})")
    total = sum(tally.values())
    print(f"200 条共产生提示 {total} 条，平均每条录音 {total / len(rows):.2f}")
    for k in ("对", "错", "无关"):
        print(f"  {k}: {tally[k]}  {samples[k]}")


if __name__ == "__main__":
    if sys.argv[1:] == ["eval"]:
        cmd_eval()
    else:
        print(__doc__)
