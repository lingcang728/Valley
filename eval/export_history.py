"""Local corpus archiver for Valley.

Reads Valley's lightweight text/diagnostic SQLite database and copies referenced Typeless
Recordings directly from %APPDATA%\\Typeless.exe\\Recordings into an independent archive
directory (e.g. eval\\corpus) so corpora and benchmarks survive future Typeless cleanups.

Outputs:
  - history.jsonl    : full entries metadata
  - dictation.jsonl  : Typeless transcripts with verified local audio
  - pairs.jsonl      : paired Valley <-> Typeless entries (with full parsed meta diagnostics)
  - distill.jsonl    : SFT / QLoRA-ready chat format (raw/draft -> Typeless refined)

Usage:
  python -I eval/export_history.py --out eval\\corpus
  python -I eval/export_history.py --no-sync --pairs-only --out eval\\corpus
"""
import argparse
from contextlib import closing
import hashlib
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"
TYPELESS_REC = Path(os.environ["APPDATA"]) / "Typeless.exe" / "Recordings"
DB = DATA / "history.sqlite3"
EXE = ROOT / "app/release/valley.exe"
UUID_RE = re.compile(r"^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$")

DISTILL_SYSTEM = (
    "你是语音听写整理器。将 <input> 中的口语识别原文整理为干净、准确、分段的书面文字："
    "修正专有名词和同音错字，去掉无意义口水词、重复和改口残句，保持原意、数字与否定不变。"
    "只输出 <output>整理后的文字</output>。"
)


def atomic_write(path: Path, content: bytes) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as temp:
        temp.write(content)
    Path(temp.name).replace(path)


def read_typeless_ogg(uid: str, db: sqlite3.Connection, has_audio_table: bool) -> bytes | None:
    if UUID_RE.match(uid):
        src = TYPELESS_REC / f"{uid}.ogg"
        if src.is_file() and not src.is_symlink():
            data = src.read_bytes()
            if data.startswith(b"OggS") and data[28:36] == b"OpusHead":
                return data
    if has_audio_table:
        row = db.execute("SELECT content FROM audio WHERE id=?", (uid,)).fetchone()
        if row:
            return row[0]
    return None


def snapshot(out: Path, verify: bool, pairs_only: bool) -> None:
    clips = out / "audio"
    clips.mkdir(parents=True, exist_ok=True)
    manifests: dict[str, list] = {key: [] for key in ("history", "dictation", "pairs", "distill")}
    new = 0
    with closing(sqlite3.connect(DB.resolve().as_uri() + "?mode=ro", uri=True)) as db:
        db.row_factory = sqlite3.Row
        cols = {r[1] for r in db.execute("PRAGMA table_info(entries)")}
        meta_sel = "meta_json" if "meta_json" in cols else "'' AS meta_json"
        has_audio_table = bool(
            db.execute("SELECT 1 FROM sqlite_master WHERE type='table' AND name='audio'").fetchone()
        )
        db.execute("BEGIN")

        paired_rows = db.execute(
            "SELECT p.v, p.t FROM pairs p JOIN entries e ON e.id=p.v ORDER BY e.started, e.id"
        ).fetchall()
        needed_t_ids = {r[1] for r in paired_rows} if pairs_only else None

        entries: dict[str, dict] = {}
        for row in db.execute(
            f"""SELECT id, source, kind, started AS start_ms, ms AS duration_ms,
                       body AS text, raw, draft, has_audio, {meta_sel}
                FROM entries ORDER BY started, id"""
        ):
            item = dict(row)
            uid = item["id"]
            if not re.fullmatch(r"v-\d+|[a-fA-F0-9-]{36}", uid):
                raise ValueError("未知的历史编号，已停止写入")
            raw_meta = item.pop("meta_json", "")
            item["meta"] = json.loads(raw_meta) if raw_meta else None
            item["audio"] = None
            has_audio = bool(item.pop("has_audio"))

            should_copy_audio = (
                has_audio
                and item["source"] == "typeless"
                and (needed_t_ids is None or uid in needed_t_ids)
            )
            if should_copy_audio:
                dest = clips / f"{uid}.ogg"
                if dest.is_symlink():
                    raise ValueError("目标音频不能是符号链接")
                if verify or not dest.exists():
                    blob = read_typeless_ogg(uid, db, has_audio_table)
                    if blob:
                        if not dest.exists():
                            atomic_write(dest, blob)
                            new += 1
                        elif verify and hashlib.sha256(dest.read_bytes()).digest() != hashlib.sha256(blob).digest():
                            raise ValueError("已有音频与源录音不同，未覆盖 " + dest.name)
                if dest.exists():
                    item["audio"] = "audio/" + dest.name

            entries[uid] = item
            manifests["history"].append(item)
            if item["source"] == "typeless" and item["kind"] == "voice_transcript" and item["text"] and has_audio:
                manifests["dictation"].append({**item, "label": "typeless_refined"})

        for v_id, t_id in paired_rows:
            v_item, t_item = entries[v_id], entries[t_id]
            pair = {"valley": v_item, "typeless": t_item}
            manifests["pairs"].append(pair)
            src_text = (v_item.get("raw") or v_item.get("draft") or "").strip()
            ref_text = (t_item.get("text") or "").strip()
            if src_text and ref_text:
                manifests["distill"].append(
                    {
                        "messages": [
                            {"role": "system", "content": DISTILL_SYSTEM},
                            {"role": "user", "content": f"<input>{src_text}</input>"},
                            {"role": "assistant", "content": f"<output>{ref_text}</output>"},
                        ],
                        "meta": {
                            "valley_id": v_id,
                            "typeless_id": t_id,
                            "audio": t_item.get("audio"),
                            "mode": v_item.get("kind"),
                            "app_rev": (v_item.get("meta") or {}).get("app_rev"),
                        },
                    }
                )

    for name, records in manifests.items():
        content = "".join(json.dumps(r, ensure_ascii=False) + "\n" for r in records)
        atomic_write(out / f"{name}.jsonl", content.encode("utf-8"))
    print({k: len(v) for k, v in manifests.items()}, "new audio", new, flush=True)


def stamp():
    paths = [DB, DB.with_suffix(".sqlite3-wal")]
    return tuple(path.stat().st_mtime_ns if path.is_file() else None for path in paths)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--watch", action="store_true")
    parser.add_argument("--verify", action="store_true")
    parser.add_argument("--no-sync", action="store_true")
    parser.add_argument("--pairs-only", action="store_true", help="仅归档双录配对涉及的音频")
    parser.add_argument("--out", type=Path, default=Path(__file__).resolve().parent / "corpus")
    args = parser.parse_args()
    previous = None
    print(args.out, flush=True)
    while True:
        try:
            if not args.no_sync:
                run = subprocess.run(
                    [str(EXE), "--sync-typeless"],
                    capture_output=True,
                    timeout=300,
                    creationflags=subprocess.CREATE_NO_WINDOW,
                )
                if run.returncode:
                    raise RuntimeError(run.stderr.decode("utf-8", "replace") or "Typeless 导入失败")
            current = stamp()
            if current != previous:
                snapshot(args.out, args.verify, args.pairs_only)
                previous = current
        except (OSError, sqlite3.Error, RuntimeError, subprocess.TimeoutExpired) as exc:
            if not args.watch:
                raise
            print("稍后重试", exc, file=sys.stderr, flush=True)
        if not args.watch:
            return
        time.sleep(60)


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
