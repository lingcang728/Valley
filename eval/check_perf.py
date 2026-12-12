"""山谷离线性能回归。按顺序检查前端、准备 SpeechIO 片段、跑 Rust 测试。

在项目根执行 python -I eval/check_perf.py。不启动桌面应用、模型或录音设备。
"""
import io
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import wave

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "app"


def fixtures(out: Path) -> None:
    import numpy as np
    import pyarrow.parquet as pq

    count = 0
    for source in sorted((ROOT / "eval/data/speechio").glob("SPEECHIO_ASR_ZH*/test.parquet")):
        selected = 0
        batches = pq.ParquetFile(source).iter_batches(
            batch_size=4, columns=["audio", "duration"], use_threads=False
        )
        for batch in batches:
            for row in batch.to_pylist():
                if not 2.5 <= row["duration"] <= 11:
                    continue
                with wave.open(io.BytesIO(row["audio"]["bytes"])) as stream:
                    if stream.getframerate() != 16000 or stream.getsampwidth() != 2:
                        raise ValueError(f"{source.name} 需要 16kHz 16-bit WAV")
                    data = stream.readframes(min(80000, stream.getnframes()))
                    pcm = np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768
                    pcm = pcm.reshape(-1, stream.getnchannels()).mean(axis=1)
                for db in (0, -30):
                    (pcm * 10 ** (db / 20)).astype("<f4").tofile(out / f"{count:03}.f32")
                    count += 1
                selected += 1
                if selected == 2:
                    break
            if selected == 2:
                break
    if not count:
        raise FileNotFoundError("缺少 eval/data/speechio 下的本地测试集")
    print(f"SpeechIO 共 {count} 个离线片段，含 -30 dB 副本", flush=True)


def main() -> None:
    pnpm = shutil.which("pnpm")
    if not pnpm:
        raise FileNotFoundError("未找到 pnpm")
    env = dict(os.environ, CARGO_BUILD_JOBS="2", RAYON_NUM_THREADS="2")
    for step in ("check", "build"):
        subprocess.run([pnpm, step], cwd=APP, env=env, check=True)
    with tempfile.TemporaryDirectory(prefix="valley-perf-") as temp:
        fixtures(Path(temp))
        env["VALLEY_PERF_FIXTURES"] = temp
        subprocess.run(
            ["cargo", "test", "--locked", "--offline", "--release", "--lib", "--",
             "--include-ignored", "--nocapture", "--test-threads=1"],
            cwd=APP / "src-tauri", env=env, check=True,
        )


if __name__ == "__main__":
    main()
