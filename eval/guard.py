"""润色防护（plan.md 5.1 / 8.2）：润色前标出受保护的片段，润色后逐项比对，不一致就整段退回识别原文。

受保护：数字（按读法比，「三点」和「3 点」算同一个）、否定词、英文词和版本号、路径和网址、
引号里的内容、命中的词典词。另外，输出长度离谱（删掉一半以上或多出三成以上）也退回。

  python -I eval/guard.py     # 跑自带的例子
"""
import re
import unicodedata

DIG = "零一二三四五六七八九"
NEGATIONS = ["不", "没", "别", "未", "无", "非", "莫", "勿", "甭"]
# 「不过」「没错」不是否定；「不对」是改口提示，润色时本来就该删
NOT_NEGATION = re.compile(r"不过|不仅|不但|不管|不论|不如|不对|不是吗|没错|无论|非常|莫非|别人|别的|分别|区别|差别|告别|无聊|除非")
LATIN = re.compile(r"[a-z][a-z0-9]*(?:[.\-_+][a-z0-9]+)*", re.I)
VERSION = re.compile(r"\bv?\d+(?:\.\d+){1,3}\b", re.I)
PATH = re.compile(r"(?:[a-z]:\\|/|~/|\./)[\w./\\-]+|https?://\S+|\b[\w-]+\.(?:com|cn|org|net|io|dev|ai|py|ts|tsx|js|json|md|exe|dll)\b", re.I)
QUOTED = re.compile(r"[「“\"『]([^」”\"』]{1,40})[」”\"』]")
FILLER_LATIN = {"uh", "um", "emm", "en", "ok", "okay", "yeah", "like"}


def _spoken(text: str) -> str:
    from run_eval import spoken_numbers  # 同一套数字读法，免得两处不一致

    return spoken_numbers(text).replace("两", "二")


def numbers(text: str) -> list[str]:
    t = re.sub(r"\s+", "", _spoken(text))
    # 两个字以上的数字串才算（「一个」「一下」里的「一」不算）；「几十」「十几」这类概数也不算
    runs = re.findall(r"[零一二三四五六七八九十百千万亿点]{2,}", t)
    return sorted(r for r in runs if not re.fullmatch(r"[十百千万亿点]+", r))


def negations(text: str) -> set[str]:
    t = NOT_NEGATION.sub("", text)
    return {n for n in NEGATIONS if n in t}


def latin(text: str) -> set[str]:
    t = unicodedata.normalize("NFKC", text)
    # 版本号和数字交给 numbers() 按读法比，这里只看英文词
    t = VERSION.sub(" ", t)
    return {w.lower() for w in LATIN.findall(t) if w.lower() not in FILLER_LATIN}


FILLERS = re.compile(r"就是说|我们说|对不对|对吧|应该说|那个|这个|就是|然后|其实|那么|嗯|呃|啊|哦|唉|诶|哎|呢|吧|嘛|啦|呀|哈")


def content(text: str) -> str:
    """去掉口水词、语气词、标点，叠词（拿了拿了、这这）只留一次：剩下的是「意思」。"""
    t = FILLERS.sub("", unicodedata.normalize("NFKC", text).lower())
    t = re.sub(r"[\W_]+", "", t)
    # 改口：「周四不对周五」只留后面的说法（被取代的一般是两三个字），删掉它不算丢
    t = re.sub(r"\w{2}(?:不对|哦不|我是说|不是不是)", "", t)
    for n in (4, 3, 2, 1):
        t = re.sub(r"(.{%d})\1+" % n, r"\1", t)
    return t


def content_loss(source: str, polished: str) -> float:
    """润色后丢掉的意思占原意的比例（按字的编辑距离里的删除数算）。删口水词不算丢。"""
    from run_eval import edit_ops

    a, b = list(content(_spoken(source))), list(content(_spoken(polished)))
    return edit_ops(a, b)["del"] / max(1, len(a))


def check(source: str, polished: str, dictionary: list[str] | None = None) -> list[str]:
    """返回不一致的原因；空列表表示可以用润色结果。"""
    reasons = []
    if not polished.strip():
        return ["输出为空"]
    a, b = len(re.sub(r"\W", "", source)), len(re.sub(r"\W", "", polished))
    if a >= 8 and (b < a * 0.5 or b > a * 1.3):
        reasons.append(f"长度 {a}→{b}")
    loss = content_loss(source, polished)
    if loss > 0.15:
        reasons.append(f"删多了 {loss:.0%}")
    na, nb = numbers(source), numbers(polished)
    if na != nb:
        reasons.append(f"数字 {na}→{nb}")
    ga, gb = negations(source), negations(polished)
    if ga != gb:
        reasons.append(f"否定 {sorted(ga)}→{sorted(gb)}")
    la, lb = latin(source), latin(polished)
    if la - lb:
        reasons.append(f"丢了 {sorted(la - lb)}")
    if lb - la:
        reasons.append(f"多了 {sorted(lb - la)}")
    for p in PATH.findall(source):
        if p not in polished:
            reasons.append(f"路径 {p}")
    for q in QUOTED.findall(source):
        if q not in polished:
            reasons.append(f"引号 {q}")
    for w in dictionary or []:
        if w.lower() in source.lower() and w.lower() not in polished.lower():
            reasons.append(f"词典词 {w}")
    return reasons


CASES = [
    # (识别原文, 润色结果, 应该通过吗)
    ("嗯那个我们周四吧不对周五下午三点开会", "我们周五下午 3 点开会。", True),  # 改口删掉「周四」是对的
    ("我们下午三点开会然后呃把报告发给我", "我们下午 3 点开会，然后把报告发给我。", True),
    ("这个版本仍然是二点一五点零", "这个版本仍然是 2.15.0。", True),
    ("先别动OAuth那块", "先动 OAuth 那块。", False),  # 否定词丢了
    ("用 grok build 跑一下 deepseek v4", "用 Grok Build 跑一下 DeepSeek V4。", True),
    ("用 grok build 跑一下 deepseek v4", "用 Grok 跑一下 DeepSeek。", False),  # 丢了英文词
    ("一共花了一百二十块", "一共花了 1200 块。", False),  # 数字改错
    ("这个我不太确定你再看看", "这个我不太确定，你再看看。", True),
    ("非常好不过还要再改", "非常好，不过还要再改。", True),
    ("文件在 src/pages/ui.tsx 里", "文件在 ui.tsx 里。", False),  # 路径被改
    ("那这是入罪还是出罪呢这是出罪既然是出罪那它就是消极构成要件", "这是出罪，是消极构成要件。", False),  # 总结掉了一半
    ("那么总之呢呃我们可以看出呢中国这个呃发展这个双层开发体系呀是非常重视零售系统的", "总之，我们可以看出中国发展双层开发体系是非常重视零售系统的。", True),
]


if __name__ == "__main__":
    import sys

    sys.stdout.reconfigure(encoding="utf-8")
    bad = 0
    for src, out, ok in CASES:
        r = check(src, out)
        passed = (not r) == ok
        bad += not passed
        print("PASS" if passed else "FAIL", src, "→", out, r)
    print(f"{len(CASES) - bad}/{len(CASES)}")
    sys.exit(1 if bad else 0)
