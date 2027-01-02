#!/usr/bin/env python3
"""山谷 Valley 防膨胀与分层依赖门禁（仅使用 Python 标准库）。

检查项：
1. git 跟踪与未忽略的新代码文件（.rs / .kt / .ts / .tsx / .py）行数不得超过 1000；
   现有已超 1000 行的文件按当前实际行数登记在 ALLOWLIST，只许降不许涨。
   确需上调上限时，必须在 ALLOWLIST 里写明原因。
2. valley-text 与 valley-store 的 Cargo.toml 依赖中不得出现 tauri / windows / jni。
"""

from __future__ import annotations

import subprocess
import sys
import tomllib
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
CODE_EXTS = {".rs", ".kt", ".ts", ".tsx", ".py"}
DEFAULT_MAX_LINES = 1000

# 超过 1000 行的现有文件允许清单：path -> (上限行数, 原因)
# 规则：只许降不许涨；确需上调时必须在原因里说明理由。
ALLOWLIST: dict[str, tuple[int, str]] = {
    "app/src-tauri/src/lib.rs": (2612, "现有桌面主控与 Tauri 命令入口，完工基线"),
    "app/src-tauri/src/win.rs": (1609, "现有 Windows 钩子壳、焦点/UIA 与浮层窗口适配，完工基线"),
    "app/src-tauri/valley-text/src/polish.rs": (1497, "现有 DeepSeek 提示词、流式整理与单测，完工基线"),
    "app/src/pages/Settings.tsx": (1474, "现有设置页 5 卡 Coverflow 与交互逻辑，完工基线"),
    "app/src-tauri/valley-store/src/words.rs": (1406, "现有 words.json 统一词典读写、迁移与单测，完工基线"),
    "android/app/src/main/java/local/valley/voice/HistoryTab.kt": (1278, "现有安卓历史页列表、筛选、翻译与详情面板，完工基线"),
    "app/src-tauri/valley-text/src/dict.rs": (1195, "现有词典匹配、召回与同音规则，完工基线"),
    "android/core/src/dictation.rs": (1169, "现有安卓口述切段、补认、云端兜底与单测，完工基线"),
    "app/src-tauri/src/lan.rs": (1047, "现有局域网直连 TLS 通道与发现协议，完工基线"),
}

BOUNDARY_CARGO_TOMLS = [
    "app/src-tauri/valley-text/Cargo.toml",
    "app/src-tauri/valley-store/Cargo.toml",
]
FORBIDDEN_DEP_PREFIXES = ("tauri", "windows", "jni")


def list_code_files(root: Path) -> list[str]:
    raw = subprocess.check_output(
        ["git", "ls-files", "--cached", "--others", "--exclude-standard", "-z"],
        cwd=root,
    )
    paths: set[str] = set()
    for item in raw.split(b"\x00"):
        if not item:
            continue
        rel = item.decode("utf-8", errors="strict").replace("\\", "/")
        p = root / rel
        if p.suffix in CODE_EXTS and p.is_file():
            paths.add(rel)
    return sorted(paths)


def count_lines(path: Path) -> int:
    return len(path.read_bytes().splitlines())


def check_line_limits(
    root: Path,
    files: list[str],
    allowlist: dict[str, tuple[int, str]] = ALLOWLIST,
    default_limit: int = DEFAULT_MAX_LINES,
) -> list[str]:
    errors: list[str] = []
    for rel, (limit, reason) in allowlist.items():
        if limit > default_limit and not reason.strip():
            errors.append(f"允许清单缺少原因：{rel}（上限 {limit} 行）")
    for rel in files:
        n = count_lines(root / rel)
        limit = allowlist[rel][0] if rel in allowlist else default_limit
        if n > limit:
            errors.append(f"文件行数超限：{rel} 当前 {n} 行，上限 {limit} 行")
    return errors


def _is_forbidden_dep(name: str) -> bool:
    low = name.strip().lower()
    for prefix in FORBIDDEN_DEP_PREFIXES:
        if low == prefix or low.startswith(f"{prefix}-") or low.startswith(f"{prefix}_"):
            return True
    return False


def _collect_deps(doc: dict) -> list[tuple[str, str]]:
    found: list[tuple[str, str]] = []
    for section in ("dependencies", "dev-dependencies", "build-dependencies"):
        table = doc.get(section)
        if isinstance(table, dict):
            for key, val in table.items():
                found.append((section, key))
                if isinstance(val, dict) and isinstance(val.get("package"), str):
                    found.append((section, val["package"]))
    targets = doc.get("target")
    if isinstance(targets, dict):
        for cfg, cfg_table in targets.items():
            if not isinstance(cfg_table, dict):
                continue
            for section in ("dependencies", "dev-dependencies", "build-dependencies"):
                table = cfg_table.get(section)
                if isinstance(table, dict):
                    full_sec = f"target.{cfg}.{section}"
                    for key, val in table.items():
                        found.append((full_sec, key))
                        if isinstance(val, dict) and isinstance(val.get("package"), str):
                            found.append((full_sec, val["package"]))
    return found


def check_crate_boundaries(root: Path, manifests: list[str] = BOUNDARY_CARGO_TOMLS) -> list[str]:
    errors: list[str] = []
    for rel in manifests:
        path = root / rel
        if not path.is_file():
            errors.append(f"缺少依赖清单：{rel}")
            continue
        doc = tomllib.loads(path.read_text(encoding="utf-8"))
        for section, dep in _collect_deps(doc):
            if _is_forbidden_dep(dep):
                errors.append(
                    f"禁止的跨层依赖：{rel} [{section}] 包含 {dep!r}（不得依赖 tauri/windows/jni）"
                )
    return errors


def self_test() -> None:
    import tempfile

    with tempfile.TemporaryDirectory() as td:
        root = Path(td)
        (root / "ok.rs").write_text("fn a() {}\n" * 1000, encoding="utf-8")
        (root / "big.rs").write_text("fn a() {}\n" * 1001, encoding="utf-8")
        (root / "allowed.rs").write_text("fn a() {}\n" * 1200, encoding="utf-8")
        errs = check_line_limits(
            root,
            ["ok.rs", "big.rs", "allowed.rs"],
            allowlist={"allowed.rs": (1200, "基线")},
        )
        assert len(errs) == 1 and "big.rs" in errs[0] and "1001" in errs[0] and "1000" in errs[0], errs

        (root / "Cargo.toml").write_text(
            '[package]\nname = "x"\n[dependencies]\nserde = "1"\n'
            '[target.\'cfg(windows)\'.dependencies]\nwin = { package = "windows-sys", version = "0.59" }\n',
            encoding="utf-8",
        )
        dep_errs = check_crate_boundaries(root, ["Cargo.toml"])
        assert len(dep_errs) == 1 and "windows-sys" in dep_errs[0], dep_errs
    print("ARCH CHECK SELF-TEST OK")


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        self_test()
        return 0
    files = list_code_files(REPO_ROOT)
    errors = check_line_limits(REPO_ROOT, files) + check_crate_boundaries(REPO_ROOT)
    if errors:
        print(f"ARCH CHECK FAILED ({len(errors)} issue(s)):", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1
    print(f"ARCH CHECK OK: {len(files)} code files checked, {len(ALLOWLIST)} allowlisted, 2 boundary crates clean.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
