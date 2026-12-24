"""从本机历史文本中挖掘个人高频专名/技术词候选。

对比现有 dictionary-v2.json、learned.json 与 seed-aliases.json，过滤通用英文停用词，
输出尚未覆盖的高频个人词表，供审阅入库或结合离线 ASR 回放提取写歪别名。

用法：
  python -I eval/mine_dictionary.py
  python -I eval/mine_dictionary.py --min-count 4 --top 120
"""
import argparse
from collections import Counter
from contextlib import closing
import json
import os
from pathlib import Path
import re
import sqlite3
import sys

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
DB = DATA / "history.sqlite3"
WORDS = DATA / "words.json"
DICT_V2 = DATA / "dictionary-v2.json"
LEARNED = DATA / "learned.json"
SEED = ROOT / "app" / "src" / "data" / "seed-aliases.json"

# 匹配英文词、驼峰词、带数字/连字符/点号/下划线的技术标识（如 PTH004, 7-Zip, Qwen3.5-4B, Claude Code）
TOKEN_RE = re.compile(
    r"(?:[0-9]+[A-Za-z][A-Za-z0-9._-]*|[A-Za-z][A-Za-z0-9]*(?:[._+-][A-Za-z0-9]+)*)"
)
BIGRAM_PROPER_RE = re.compile(r"\b([A-Z][a-zA-Z0-9]{1,20})\s+([A-Z][a-zA-Z0-9]{1,20})\b")
CN_MIXED_RE = re.compile(r"(?:[A-Za-z0-9]{1,12}[\u4e00-\u9fff]{1,3}|[\u4e00-\u9fff]{1,3}[A-Za-z0-9]{1,12})")

COMMON_EN = {
    "the", "and", "for", "with", "this", "that", "you", "are", "not", "but", "can", "have",
    "from", "one", "all", "just", "like", "what", "how", "will", "very", "good", "time",
    "make", "know", "more", "also", "then", "only", "some", "when", "into", "your", "they",
    "them", "their", "about", "would", "could", "should", "there", "where", "which", "been",
    "were", "being", "here", "much", "most", "other", "than", "well", "still", "even", "back",
    "after", "first", "really", "think", "want", "need", "right", "going", "okay", "ok",
    "yes", "yeah", "please", "thank", "thanks", "hello", "help", "work", "use", "using",
    "used", "new", "now", "see", "get", "got", "let", "say", "said", "way", "out", "over",
    "down", "off", "too", "two", "three", "four", "five", "six", "seven", "eight", "nine",
    "ten", "look", "give", "take", "come", "find", "tell", "ask", "feel", "try", "leave",
    "call", "keep", "put", "mean", "become", "show", "run", "move", "live", "believe",
    "bring", "happen", "write", "provide", "sit", "stand", "lose", "pay", "meet", "include",
    "continue", "set", "learn", "change", "lead", "understand", "watch", "follow", "stop",
    "create", "speak", "read", "allow", "add", "spend", "grow", "open", "walk", "win",
    "offer", "remember", "love", "consider", "appear", "buy", "wait", "serve", "die", "send",
    "expect", "build", "stay", "fall", "cut", "reach", "kill", "remain", "check", "file",
    "code", "text", "data", "page", "list", "user", "name", "type", "line", "part", "word",
    "note", "plan", "mode", "test", "copy", "save", "edit", "view", "step", "done", "next",
    "last", "best", "same", "each", "many", "such", "both", "any", "our", "his", "her", "its",
    "who", "why", "has", "had", "did", "does", "was", "may", "might", "must", "shall",
    "dont", "cant", "wont", "im", "ive", "youre", "thats", "its", "really", "actually",
    "basically", "probably", "maybe", "always", "never", "often", "sometimes", "before",
    "because", "while", "since", "though", "although", "however", "through", "between",
    "under", "above", "below", "again", "already", "another", "around", "away", "better",
    "different", "every", "example", "great", "important", "little", "long", "might", "number",
    "people", "place", "point", "problem", "question", "second", "small", "something", "start",
    "system", "thing", "things", "today", "together", "without", "world", "years", "year",
    "day", "days", "week", "month", "hour", "minute", "second", "version", "update", "project",
    "model", "prompt", "script", "folder", "window", "screen", "button", "click", "input",
    "output", "error", "issue", "check", "local", "audio", "video", "image", "photo", "music",
    "style", "color", "design", "layout", "format", "table", "title", "header", "footer",
    "content", "detail", "summary", "report", "result", "score", "level", "value", "state",
    "status", "config", "option", "setting", "default", "custom", "auto", "manual", "simple",
    "clean", "fast", "slow", "high", "low", "full", "empty", "open", "close", "start", "end",
    "true", "false", "null", "none", "auto", "self", "main", "base", "core", "plus", "mini",
    "pro", "max", "lite", "free", "paid", "beta", "alpha", "demo", "live", "real", "fake",
    "old", "bad", "big", "short", "hard", "easy", "nice", "cool", "fine", "sure", "sorry",
    "please", "maybe", "almost", "enough", "either", "neither", "whether", "rather", "quite",
    "pretty", "totally", "exactly", "directly", "simply", "clearly", "easily", "quickly",
    "slowly", "usually", "normally", "generally", "especially", "actually", "currently",
    "recently", "finally", "already", "instead", "otherwise", "therefore", "moreover",
    "assignment", "document", "section", "chapter", "answer", "response", "message", "comment",
    "review", "feedback", "feature", "function", "method", "class", "object", "string",
    "array", "index", "count", "total", "limit", "range", "order", "group", "match", "search",
    "filter", "query", "parse", "print", "write", "store", "cache", "memory", "process",
    "thread", "server", "client", "remote", "cloud", "network", "request", "session", "token",
    "key", "keys", "path", "link", "site", "web", "app", "apps", "tool", "tools", "task",
    "tasks", "agent", "agents", "skill", "skills", "rule", "rules", "chat", "voice", "talk",
    "record", "history", "log", "logs", "bug", "fix", "diff", "git", "branch", "commit",
    "push", "pull", "merge", "repo", "fork", "clone", "sync", "import", "export", "backup",
    "download", "upload", "install", "remove", "delete", "clear", "reset", "reload", "refresh",
    "debug", "trace", "build", "release", "package", "bundle", "binary", "target", "source",
    "http", "https", "www", "com", "org", "net", "cn", "io", "dev", "ai", "app", "html",
    "css", "json", "yaml", "toml", "txt", "pdf", "png", "jpg", "svg", "wav", "ogg", "mp3",
    "mp4", "zip", "exe", "dll", "log", "md", "py", "rs", "ts", "tsx", "js", "jsx",
}


def norm_key(s: str) -> str:
    return re.sub(r"[\s\-_]+", "", s).lower()


def load_known_terms() -> set[str]:
    known: set[str] = set()
    if WORDS.is_file():
        data = json.loads(WORDS.read_text(encoding="utf-8"))
        for e in data.get("words") or []:
            if e.get("deleted"):
                continue
            c = e.get("canonical", "").strip()
            if c:
                known.add(norm_key(c))
            for a in e.get("aliases") or []:
                if a.strip():
                    known.add(norm_key(a))
        return known
    for p in (DICT_V2, LEARNED, SEED):
        if not p.is_file():
            continue
        data = json.loads(p.read_text(encoding="utf-8"))
        entries = data.get("entries") or data.get("learned") or []
        for e in entries:
            c = e.get("canonical", "").strip()
            if c:
                known.add(norm_key(c))
            for a in e.get("aliases") or []:
                if a.strip():
                    known.add(norm_key(a))
    return known


def is_interesting(token: str) -> bool:
    if len(token) < 2 or len(token) > 36:
        return False
    low = token.lower()
    if low in COMMON_EN:
        return False
    if token.isdigit():
        return False
    # 明确有专名/技术特征：含大写（非纯首字母普通句首词稍后看频次与形态）、驼峰、数字、符号
    has_inner_upper = any(c.isupper() for c in token[1:])
    has_digit = any(c.isdigit() for c in token)
    has_sym = any(c in "._-+" for c in token)
    all_upper = token.isupper() and len(token) >= 2
    if has_inner_upper or has_digit or has_sym or all_upper:
        return True
    # 首字母大写但非通用词，或纯小写较长特殊词（如 vibecoding, typeless, antigravity）
    if len(token) >= 4:
        return True
    return False


def mine(db_path: Path, min_count: int, top_n: int) -> dict:
    known = load_known_terms()
    forms: dict[str, Counter] = {}
    totals: Counter = Counter()
    bigrams: Counter = Counter()
    total_rows = 0

    with closing(sqlite3.connect(db_path.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        for (body,) in db.execute(
            "SELECT body FROM entries WHERE source='typeless' AND kind='voice_transcript' AND body<>''"
        ):
            total_rows += 1
            seen_in_row = set()
            for m in TOKEN_RE.finditer(body):
                tok = m.group(0).strip("._+-")
                if not is_interesting(tok):
                    continue
                k = norm_key(tok)
                if len(k) < 2:
                    continue
                forms.setdefault(k, Counter())[tok] += 1
                if k not in seen_in_row:
                    totals[k] += 1
                    seen_in_row.add(k)
            for m in BIGRAM_PROPER_RE.finditer(body):
                bg = f"{m.group(1)} {m.group(2)}"
                if m.group(1).lower() in COMMON_EN and m.group(2).lower() in COMMON_EN:
                    continue
                bigrams[bg] += 1

    missing_single = []
    covered_single = []
    for k, doc_count in totals.most_common():
        if doc_count < min_count:
            break
        canonical = forms[k].most_common(1)[0][0]
        # 过滤只以纯全小写出现且像普通英文的词（除非频率很高或本身有驼峰/数字/大写）
        variants = dict(forms[k].most_common(4))
        has_special = any(
            (any(c.isupper() for c in f) or any(c.isdigit() for c in f) or any(c in "._-+" for c in f))
            for f in variants
        )
        if not has_special and doc_count < max(min_count * 2, 8):
            continue
        item = {"canonical": canonical, "doc_count": doc_count, "variants": variants}
        if k in known:
            covered_single.append(item)
        else:
            missing_single.append(item)

    missing_bigrams = [
        {"canonical": bg, "count": cnt}
        for bg, cnt in bigrams.most_common(80)
        if cnt >= min_count and norm_key(bg) not in known
    ]

    return {
        "scanned_typeless_rows": total_rows,
        "known_term_keys": len(known),
        "missing_terms": missing_single[:top_n],
        "missing_bigrams": missing_bigrams[:40],
        "top_covered_terms": covered_single[:30],
    }


def main() -> None:
    sys.stdout.reconfigure(encoding="utf-8")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--db", type=Path, default=DB)
    parser.add_argument("--min-count", type=int, default=4)
    parser.add_argument("--top", type=int, default=100)
    parser.add_argument("--out", type=Path, default=ROOT / "eval" / "results" / "mined-terms.json")
    args = parser.parse_args()

    res = mine(args.db, args.min_count, args.top)
    args.out.parent.mkdir(parents=True, exist_ok=True)
    args.out.write_text(json.dumps(res, ensure_ascii=False, indent=2), encoding="utf-8")
    print(f"Scanned {res['scanned_typeless_rows']} Typeless rows | known keys={res['known_term_keys']}")
    print(f"Top {min(40, len(res['missing_terms']))} missing single terms (saved full to {args.out}):")
    for item in res["missing_terms"][:40]:
        print(f"  {item['doc_count']:4d}  {item['canonical']:24s}  {item['variants']}")
    print(f"\nTop {min(20, len(res['missing_bigrams']))} missing proper bigrams:")
    for item in res["missing_bigrams"][:20]:
        print(f"  {item['count']:4d}  {item['canonical']}")


if __name__ == "__main__":
    main()
