"""Check the normal and delay-load imports of the x64 release."""
import mmap
import struct
import sys
from pathlib import Path


def imports(path):
    with path.open("rb") as file, mmap.mmap(file.fileno(), 0, access=mmap.ACCESS_READ) as data:
        def get(fmt, offset):
            return struct.unpack_from("<" + fmt, data, offset)

        pe, = get("I", 60)
        magic, machine, count, size = get("4sHH12xH", pe)
        opt = pe + 24
        if (magic, machine, get("H", opt)) != (b"PE\0\0", 0x8664, (523,)):
            raise ValueError(f"Expected x64 PE: {path}")
        sections = [get("III", opt + size + 40*i + 12) for i in range(count)]

        def offset(rva):
            for start, length, raw in sections:
                if start <= rva < start + length:
                    return raw + rva - start
            raise ValueError(f"Invalid RVA in {path}")

        for index, stride, name in [(1, 20, 12), (13, 32, 4)]:
            rva, length = get("II", opt + 112 + 8*index)
            if rva:
                base = offset(rva)
                for pos in range(base, base + length, stride):
                    entry, = get("I", pos + name)
                    if not entry:
                        break
                    start = offset(entry)
                    yield data[start:data.find(b"\0", start)].decode("ascii").lower(), index == 13


def check(exe, runtime):
    packaged = {p.name.lower(): p for p in runtime.glob("*.dll")}
    if "transcribe.dll" not in packaged:
        raise SystemExit("Missing transcribe.dll")
    system = set("""kernel32.dll user32.dll advapi32.dll bcrypt.dll bcryptprimitives.dll comctl32.dll
                    crypt32.dll dwmapi.dll gdi32.dll imm32.dll iphlpapi.dll mmdevapi.dll msimg32.dll
                    ntdll.dll ole32.dll oleaut32.dll shell32.dll shlwapi.dll ws2_32.dll nvcuda.dll vulkan-1.dll""".split())
    # Windows N 版没有，只许延迟加载。
    optional = {"mfplat.dll", "mfreadwrite.dll"}
    failures = []
    for path in [exe, *packaged.values()]:
        for name, delayed in imports(path):
            if delayed and name in optional:
                continue
            if name not in packaged and name not in system and not name.startswith(("api-ms-win-", "ext-ms-win-")):
                failures.append(f"{path.name} -> {name}")
    if failures:
        raise SystemExit("\n".join(failures))
    print(f"PE OK: {exe.name} + {len(packaged)} DLLs")


if __name__ == "__main__":
    check(*map(Path, sys.argv[1:]))
