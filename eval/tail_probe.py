"""Offline release simulation. No audio or transcripts written to disk."""
import argparse
import array
import json
import os
from pathlib import Path
import statistics
import struct
import subprocess
import time
import wave

ROOT = Path(__file__).resolve().parents[1]
GOLD = ROOT / "eval/corpus/golden"


def samples():
    for line in (GOLD / "expected.jsonl").read_text("utf8").splitlines():
        row = json.loads(line)
        path = GOLD / "wav" / Path(row["wav"]).name
        with wave.open(str(path)) as w:
            assert (w.getnchannels(), w.getframerate(), w.getsampwidth()) == (1, 16000, 2)
            if w.getnframes() > 15 * 16000:
                continue
            pcm = array.array("h", w.readframes(w.getnframes()))
        energy = [sum(v*v for v in pcm[i:i+160])/160 for i in range(0,len(pcm),160)]
        # Last frame above -44 dBFS. Simulate release 160 ms before acoustic end.
        end = 160 * max(i+1 for i,e in enumerate(energy) if e > 206**2)
        release = max(0, end - 2560)
        pcm.extend([0]*3200)
        quiet = array.array("f", (x / 32768 * (0.32 if i >= release else 1)
                                   for i,x in enumerate(pcm)))
        yield quiet, release, clean(row["raw"])


def clean(text):
    return "".join(c for c in text.lower() if c.isalnum())


def reply(proc):
    for line in proc.stdout:
        if b"@@VALLEY " in line:
            row = json.loads(line.split(b"@@VALLEY ",1)[1])
            if row.get("error"):
                raise RuntimeError(row["error"])
            return row
    raise RuntimeError(f"Engine exited: {proc.poll()}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("backend", choices=["cuda", "cpu", "vulkan"])
    parser.add_argument("--exe", type=Path, default=ROOT/"app/release/valley.exe")
    args = parser.parse_args()
    runtime = ROOT / "runtime/transcribe.cpp"
    model = next((ROOT / "runtime").rglob("cohere*.gguf"))
    with subprocess.Popen([args.exe, "--engine", next(runtime.rglob("transcribe.dll")).parent, model],
                          env=dict(os.environ, VALLEY_ASR_BACKEND=args.backend, VK_LOADER_LAYERS_DISABLE="~implicit~"),
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE) as proc:
        ready = reply(proc)
        print("loaded", ready["backend"], ready["ms"],flush=True)
        if args.backend not in ready["backend"].lower():
            raise RuntimeError("Backend mismatch")
        windows = [0, 70, 120, 140, 200]
        results = {ms: [] for ms in windows}
        baseline = []
        for idx,(pcm,release,ref) in enumerate(samples()):
            if args.backend == "cuda":
                proc.stdin.write(struct.pack("<BIQQ",2,len(pcm),idx,999)+pcm.tobytes())
                proc.stdin.flush()
                full = clean(reply(proc)["text"])
                baseline.append(full.endswith(ref[-1:]))
            for ms in windows[idx%5:] + windows[:idx%5]:
                data = pcm[:release+16*ms]
                t = time.perf_counter()
                proc.stdin.write(struct.pack("<BIQQ",2,len(data),idx,ms)+data.tobytes())
                proc.stdin.flush()
                got = clean(reply(proc)["text"])
                duration = 1000*(time.perf_counter()-t)
                if args.backend != "cuda":
                    print("recognized characters",len(got),flush=True)
                    if not got:
                        raise RuntimeError("Empty result")
                    return
                results[ms].append((int(not got.endswith(ref[-1:])),ms+duration))
        for ms,rows in results.items():
            print(ms, "additional losses",sum(row[0] for row,ok in zip(rows,baseline) if ok),"/",sum(baseline),
                  "last-character mismatch", sum(r[0] for r in rows), "/", len(rows),
                  "median release-to-ASR ms",round(statistics.median(r[1] for r in rows)),
                  "paired delta vs 0", round(statistics.median(r[1]-b[1] for r,b in zip(rows,results[0]))))


if __name__ == "__main__":
    main()
