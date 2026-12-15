"""LoRA v2 训练标签：让 DeepSeek 离线给本地 ASR 原文写「最小编辑忠实稿」。

用户 2026-12-15 同意：把语料里的（本地 ASR 原文, Typeless 参考稿）一次性发给 DeepSeek 造标签；运行时仍然 0 云端。

输入 = 和生产完全一样的东西：ASR 原文 → 口癖规整 → 词典替换 → 按 420 字切块，<terms> 里放词典命中、
上下文词和错音记忆提示（polish.rs::run_tidy 同款）。每块单独标注，训练和推理对得上。

标签要学 DeepSeek 的长处（删重复、删改口、修专名），不学它的短处（分段、列点、意译）。
标完用生产护栏（valley.exe --guard）过一遍，生产会退回的样本不进训练集。

省钱的几道闸：
  * 默认不在高峰时段跑（北京时间工作日 9–12、14–18 点价格翻倍），要跑加 --allow-peak；
  * --max-yuan 花费上限，到了就不再发新请求（默认 ¥5）；
  * 系统提示固定不变，DeepSeek 会命中缓存；
  * 断点续跑：已标过的块不再请求。

key 只从本机 %APPDATA%/local.valley.voice/config.json 读，不打印、不写进任何文件。

用法：
  python -I eval/distill_targets.py --dry-run              # 只看一条请求长什么样，不联网
  python -I eval/distill_targets.py --limit 40             # 试跑 40 条，看质量和花费
  python -I eval/distill_targets.py                         # 全量（断点续跑）
"""

from __future__ import annotations

import argparse
import difflib
import json
import random
import re
import sys
import threading
import time
import urllib.error
import urllib.request
from collections import Counter
from concurrent.futures import FIRST_COMPLETED, ThreadPoolExecutor, wait
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import local_loop as ll  # noqa: E402

pb = ll.pb
bls = ll.bls

CORPUS = Path("G:/ValleyCorpus/train5000")
CHUNK_CHARS = 420  # 与 polish.rs::run_tidy 一致
PROMPT_VER = "distill-v2"

SYSTEM = """你是语音听写的“标准答案”标注员。每次给你三样东西：
1. <asr>：本地语音识别的原文（已做过词典替换）。这是整理模型将来要处理的输入。
2. <reference>：同一段录音由另一款输入法写成的稿子。它听得更准，但会大幅改写、分段、列点。只把它当作“这段话实际说了什么”的证据，不要模仿它的写法。
3. <terms>：可能出现的专名，以及已知的“错→正”听写错误。

请输出 <asr> 的最小编辑忠实整理稿：
- 修正听错的字和专名：只有当 <asr> 里有读音相近的对应片段，并且 <reference> 或 <terms> 能证明正确写法时才改。
- 删掉口头语（嗯、呃、啊，以及当口癖用的“那个”“就是”“然后”）、结巴、连续重复，以及说一半又改口的残句（保留改口之后的说法）。
- 补全标点，按语气断句。
- 保持原来的语序、用词、人称和语气。不意译、不总结、不精简有内容的话，不换成更书面的说法。
- 不分段、不列点、不加标题、不用 Markdown，全文写成一段。
- 数字、否定词（不、没、别、无、非、未）和英文专名照实保留，除非是明显听错的专名。
- <reference> 里有、但 <asr> 里完全没有对应内容的话，不要补：那是识别时丢掉的，整理时无从得知。
- <asr> 里有、<reference> 里没有的内容，只要不是口癖、重复或改口残句，就保留。
- <asr> 可能只是整段录音的一部分，而 <reference> 是整段：只整理 <asr> 这一部分。
- 整理稿的开头和结尾必须分别对应 <asr> 的开头和结尾。<reference> 往往比 <asr> 长，它前后多出来的话一个字都不要写进来；<asr> 在半句话处结束，整理稿也在那里结束。

只输出 <output>整理稿</output>，不要解释。"""

# DeepSeek 官网价（元 / 百万 token，2026-12-15 核对）：闲时 (缓存命中, 未命中, 输出)；高峰翻倍。与 polish.rs 一致。
PRICE = {"flash": (0.02, 1.0, 4.0), "pro": (0.15, 4.5, 13.5)}
BJ = timezone(timedelta(hours=8))


def is_peak(now: datetime | None = None) -> bool:
    t = (now or datetime.now(BJ)).astimezone(BJ)
    return t.weekday() < 5 and (9 <= t.hour < 12 or 14 <= t.hour < 18)


def cost_yuan(model: str, usage: dict, peak: bool) -> float:
    h, m, o = PRICE["pro" if "pro" in model else "flash"]
    prompt = usage.get("prompt_tokens", 0)
    hit = usage.get("prompt_cache_hit_tokens", 0)
    miss = usage.get("prompt_cache_miss_tokens", prompt - hit)
    return (hit * h + miss * m + usage.get("completion_tokens", 0) * o) * (2 if peak else 1) / 1e6


def load_cfg() -> dict:
    cfg = json.loads((ll.DATA / "config.json").read_text(encoding="utf-8-sig"))
    if not (cfg.get("api_base", "").strip() and cfg.get("api_model", "").strip() and cfg.get("api_key", "").strip()):
        raise SystemExit("config.json 里没有配好 DeepSeek 的 api_base / api_model / api_key")
    return cfg


def build_jobs(corpus: Path, min_sim: float) -> list[dict]:
    """每条录音 → 若干块，输入构造与生产 run_tidy 一致。"""
    rows = [json.loads(l) for l in (corpus / "asr_clean.jsonl").read_text(encoding="utf-8").splitlines() if l.strip()]
    rules = pb.load_alias_rules()
    mem_path = ll.TRAIN_DIR / "mistake_memory.json"
    memory = json.loads(mem_path.read_text(encoding="utf-8"))["confusions"] if mem_path.is_file() else []
    jobs = []
    for r in rows:
        if not r.get("asr_ok") or not r.get("raw_asr", "").strip():
            continue
        # 参考稿和识别差太远的多半是翻译稿、错配或整段没听到，标出来也学不到东西。
        if r.get("raw_sim", 0) < min_sim:
            continue
        draft, hits = pb.apply_dict(pb.normalize_text(r["raw_asr"]), rules)
        terms = list(hits)
        for t in bls.extra_context_terms(draft):
            if t not in terms:
                terms.append(t)
        chunks = [c for c in pb.split_chunks(draft, CHUNK_CHARS) if c.strip()]
        for k, ch in enumerate(chunks):
            ch_terms = list(terms[:12])
            for pair in ll.retrieve_rag_hints(ch, memory, max_pairs=5):
                if pair not in ch_terms:
                    ch_terms.append(pair)
            jobs.append({
                "key": f"{r['id']}#{k}",
                "id": r["id"],
                "k": k,
                "n_chunks": len(chunks),
                "stratum": r.get("stratum", ""),
                "input": ch,
                "hits": hits,
                "terms": ch_terms[:15],
                "reference": r["reference"],
            })
    return jobs


def user_message(job: dict) -> str:
    terms = "、".join(job["terms"]) if job["terms"] else "（无）"
    return f"<terms>{terms}</terms>\n<asr>{job['input']}</asr>\n<reference>{job['reference']}</reference>"


def call(cfg: dict, job: dict, timeout: float = 60) -> tuple[str, dict, str, bool]:
    """返回 (内容, usage, 实际服务的型号, 是否被截断)。"""
    base = cfg["api_base"].strip().rstrip("/")
    url = base if base.endswith("/chat/completions") else f"{base}/chat/completions"
    body = json.dumps({
        "model": cfg["api_model"].strip(),
        "temperature": 0,
        "max_tokens": max(256, len(job["input"]) * 2 + 64),
        "messages": [{"role": "system", "content": SYSTEM}, {"role": "user", "content": user_message(job)}],
        # deepseek-flash 默认先思考：推理 token 会吃掉输出额度（试跑 40 块截断 36 块），还按输出计费。标注用不上，关掉。
        "thinking": {"type": "disabled"},
    }, ensure_ascii=False).encode("utf-8")
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + cfg["api_key"].strip()}
    delay = 2.0
    for attempt in range(5):
        try:
            req = urllib.request.Request(url, data=body, headers=headers)
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                v = json.load(resp)
            truncated = v["choices"][0].get("finish_reason") == "length"
            return v["choices"][0]["message"]["content"] or "", v.get("usage", {}), v.get("model", ""), truncated
        except urllib.error.HTTPError as e:
            # 401/402/400 重试也没用；只有限流和服务端错误才退避重试。错误里不带请求头，不会泄露 key。
            if e.code not in (429, 500, 502, 503, 504) or attempt == 4:
                raise RuntimeError(f"HTTP {e.code}: {e.read()[:200].decode('utf-8', 'replace')}") from None
        except OSError as e:  # URLError、超时、连接断开、SSL 握手 / 记录错误（试跑遇到过 BAD_RECORD_MAC）都是 OSError
            if attempt == 4:
                raise RuntimeError(f"网络错误：{type(e).__name__}") from None
        time.sleep(delay)
        delay *= 2
    raise RuntimeError("重试用尽")


OUTPUT_RE = re.compile(r"<output>(.*?)(?:</output>|$)", re.S)
FORMAT_RE = re.compile(r"\n|^\s*(?:[-*•]|\d+[.、)])\s|#{1,6}\s|\*\*")


def extract(content: str) -> str:
    m = OUTPUT_RE.search(content)
    return (m.group(1) if m else content).strip()


CONTENT_RE = re.compile(r"[^\W_]", re.U)


def _content(s: str) -> str:
    return "".join(CONTENT_RE.findall(s.lower()))


def overhang(src: str, out: str, ref: str) -> list[str]:
    """标签首尾多出、原文里没有、参考稿里却有的字：DeepSeek 顺着参考稿续写了（试跑里见过「……的操作，好吧？他是不」）。"""
    a, b, r = _content(src), _content(out), _content(ref)
    blocks = [m for m in difflib.SequenceMatcher(None, a, b, autojunk=False).get_matching_blocks() if m.size]
    if not blocks:
        return ["和原文对不上"]
    head, tail = b[: blocks[0].b], b[blocks[-1].b + blocks[-1].size:]
    why = []
    if len(head) >= 2 and head in r:
        why.append(f"开头续写 {head[:12]}")
    if len(tail) >= 2 and tail in r:
        why.append(f"结尾续写 {tail[:12]}")
    return why


def judge(guard: ll.RustGuard, job: dict, target: str) -> list[str]:
    """生产会退回的标签不能拿来训练：同一把生产护栏，再加“不许分段列点”“不许续写参考稿”。"""
    if not target:
        return ["输出为空"]
    reasons = []
    if FORMAT_RE.search(target):
        reasons.append("分段或列点")
    reasons += overhang(job["input"], target, job["reference"])
    g, _ = guard.check(job["input"], target, job["hits"], job["terms"][:12])
    return reasons + g


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--corpus", type=Path, default=CORPUS)
    ap.add_argument("--out", default="distill.jsonl")
    ap.add_argument("--limit", type=int, default=0, help="只标这么多块（试跑用，随机抽）")
    ap.add_argument("--seed", type=int, default=20261215)
    ap.add_argument("--min-sim", type=float, default=0.35, help="识别和参考稿相似度低于这个的整条跳过")
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--max-yuan", type=float, default=5.0, help="本次花费上限（元），到了就不再发新请求")
    ap.add_argument("--allow-peak", action="store_true", help="允许在高峰时段（价格翻倍）跑")
    ap.add_argument("--dry-run", action="store_true", help="只打印一条请求，不联网")
    args = ap.parse_args()

    jobs = build_jobs(args.corpus, args.min_sim)
    out_path = args.corpus / args.out
    done: dict[str, dict] = {}
    if out_path.is_file():
        for l in out_path.read_text(encoding="utf-8").splitlines():
            if l.strip():
                r = json.loads(l)
                if not r.get("error"):
                    done[r["key"]] = r
    todo = [j for j in jobs if j["key"] not in done]
    if args.limit:
        random.Random(args.seed).shuffle(todo)
        todo = todo[: args.limit]
    chars = sum(len(j["input"]) + len(j["reference"]) for j in todo)
    print(f"[distill] 块 {len(jobs)}（录音 {len({j['id'] for j in jobs})} 条），已标 {len(done)}，本次 {len(todo)}，本次输入约 {chars:,} 字", flush=True)

    if args.dry_run:
        if todo:
            print("---- system ----\n" + SYSTEM + "\n---- user ----\n" + user_message(todo[0]))
        return
    if not todo:
        return
    peak = is_peak()
    if peak and not args.allow_peak:
        raise SystemExit("现在是 DeepSeek 高峰时段（北京时间工作日 9–12、14–18 点，价格翻倍）。闲时再跑，或加 --allow-peak。")

    cfg = load_cfg()
    guard = ll.RustGuard()
    lock = threading.Lock()
    spent = 0.0
    tokens = Counter()
    stats = Counter()
    reasons = Counter()
    t0 = time.perf_counter()
    fout = out_path.open("a", encoding="utf-8")

    def work(job: dict) -> dict:
        try:
            content, usage, model, truncated = call(cfg, job)
            return {"job": job, "content": content, "usage": usage, "model": model, "truncated": truncated}
        except Exception as e:  # noqa: BLE001
            return {"job": job, "error": str(e)}

    try:
        with ThreadPoolExecutor(max_workers=args.workers) as pool:
            queue = iter(todo)
            running = set()
            stop = False
            while True:
                while not stop and len(running) < args.workers:
                    job = next(queue, None)
                    if job is None:
                        break
                    running.add(pool.submit(work, job))
                if not running:
                    break
                finished, running = wait(running, return_when=FIRST_COMPLETED)
                for f in finished:
                    res = f.result()
                    job = res["job"]
                    rec = {k: job[k] for k in ("key", "id", "k", "n_chunks", "stratum", "input", "terms", "hits")}
                    rec["prompt_ver"] = PROMPT_VER
                    if "error" in res:
                        rec["error"] = res["error"]
                        stats["error"] += 1
                        print(f"  ! {job['key']} {res['error']}", flush=True)
                        if res["error"].startswith(("HTTP 401", "HTTP 402", "HTTP 400")):
                            stop = True  # key、余额或请求格式有问题，继续发只会一直失败
                    else:
                        target = extract(res["content"])
                        usage = res["usage"]
                        c = cost_yuan(res["model"], usage, peak)
                        why = ["截断"] if res["truncated"] else judge(guard, job, target)
                        rec.update({"target": target, "ok": not why, "guard_reasons": why, "model": res["model"],
                                    "usage": usage, "cost_yuan": round(c, 6), "peak": peak})
                        with lock:
                            spent += c
                            tokens["prompt"] += usage.get("prompt_tokens", 0)
                            tokens["hit"] += usage.get("prompt_cache_hit_tokens", 0)
                            tokens["completion"] += usage.get("completion_tokens", 0)
                        stats["ok" if not why else "rejected"] += 1
                        for w in why:
                            reasons[re.split(r"[ \d{\[]", w)[0]] += 1
                        if spent >= args.max_yuan and not stop:
                            stop = True
                            print(f"  到达花费上限 ¥{args.max_yuan}，不再发新请求，等在途的做完。", flush=True)
                    fout.write(json.dumps(rec, ensure_ascii=False) + "\n")
                    fout.flush()
                    n = sum(stats.values())
                    if n % 25 == 0 or n == len(todo):
                        print(f"  [{n:5d}/{len(todo)}] 通过 {stats['ok']} 退回 {stats['rejected']} 失败 {stats['error']} "
                              f"花费 ¥{spent:.4f} 用时 {time.perf_counter() - t0:.0f}s", flush=True)
    finally:
        fout.close()
        guard.close()

    n_ok = stats["ok"] + stats["rejected"]
    print(f"\n[distill] 完成 {n_ok} 块：通过 {stats['ok']}，护栏退回 {stats['rejected']}，请求失败 {stats['error']}")
    if reasons:
        print("  退回原因：" + "，".join(f"{k} {v}" for k, v in reasons.most_common()))
    if n_ok:
        hit_rate = tokens["hit"] / max(1, tokens["prompt"])
        per = spent / n_ok
        remaining = len([j for j in jobs if j["key"] not in done]) - n_ok
        print(f"  token：输入 {tokens['prompt']:,}（缓存命中 {hit_rate:.0%}），输出 {tokens['completion']:,}")
        print(f"  花费 ¥{spent:.4f}（{'高峰' if peak else '闲时'}价），每块 ¥{per:.5f}；剩下 {max(0, remaining)} 块按闲时价约 ¥{per / (2 if peak else 1) * max(0, remaining):.2f}")


if __name__ == "__main__":
    main()
