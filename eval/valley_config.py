"""读山谷的 config.json。Key 存盘时用 Windows 账户加密过（dpapi: 开头），这里解开；旧的明文照样能读。"""
import ctypes
import json
from ctypes import wintypes
from pathlib import Path


class _Blob(ctypes.Structure):
    _fields_ = [("n", wintypes.DWORD), ("p", ctypes.POINTER(ctypes.c_char))]


def _open(sealed: str) -> str:
    if not sealed.startswith("dpapi:"):
        return sealed
    raw = bytes.fromhex(sealed[6:])
    src, out = _Blob(len(raw), ctypes.create_string_buffer(raw, len(raw))), _Blob()
    if not ctypes.windll.crypt32.CryptUnprotectData(ctypes.byref(src), None, None, None, None, 1, ctypes.byref(out)):
        raise SystemExit("config.json 里的 Key 解不开：要用存它的那个 Windows 账户运行")
    try:
        return ctypes.string_at(out.p, out.n).decode()
    finally:
        ctypes.windll.kernel32.LocalFree(ctypes.cast(out.p, ctypes.c_void_p))


def load(path: Path) -> dict:
    cfg = json.loads(path.read_text(encoding="utf-8-sig"))
    for k in ("api_key", "cloud_key"):
        cfg[k] = _open(cfg.get(k) or "")
    return cfg
