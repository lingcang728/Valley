"""短句与保意回归测试：直接调用 `valley.exe --pipeline` 走真实生产管线（本地规则 + 词典 + DeepSeek deep-v7）。

用法：
  python -I eval/short_regression.py [--exe app/release/valley.exe] [--offline]

默认调用已配置的 DeepSeek API 跑 16 条代表性短句（约 0.01~0.02 元）：
  - 本地保护：嗯？ / 你只回一个嗯字 / 我现在在家 / 放在在线文档里 / 深度认证服务 / TypeScript 项目
  - 历史误改回归：Linux 不改 Linuxdo / 认真的点不改认真地看 / 聚集进化聚集造破→取其精华去其糟粕 / 山谷管理→山谷Valley
  - 既有纠错胜例防退化：38张图 / 5000字+5小时限额+MSIX / 千问三ASR / Astra / 会话 / 保留粗口情绪词
"""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DATA = Path(os.environ["APPDATA"]) / "local.valley.voice"

# (名称, 识别原文, 屏幕上下文, 必须包含的片段, 禁止包含的片段)
CASES: list[tuple[str, str, str, list[str], list[str]]] = [
    ("极短应答-嗯？", "嗯？", "", ["嗯"], []),
    ("实义嗯字", "你只回一个嗯字。", "", ["嗯", "字"], ["回一个字"]),
    ("同字相连-在家", "我现在在家。", "", ["现在在家"], ["现在家"]),
    ("同字相连-在线文档", "放在在线文档里。", "", ["放在在线文档里"], ["放在线文档里"]),
    ("合法词-深度认证", "这是一个深度认证服务。", "", ["深度认证"], ["深度润色"]),
    ("听写语境-深度认证纠偏", "打开山谷的深度认证模式听写。", "", ["深度润色"], ["深度认证"]),
    ("合法词-TypeScript", "这是 TypeScript 项目。", "", ["TypeScript"], ["Typeless"]),
    ("合法词-Linux不改Linuxdo", "OK,在这个Linux的话,来帮我看看这个人说的这些问题,我们主要是Linux的问题。", "", ["Linux"], ["Linuxdo"]),
    ("合法词-精神不改轻声", "这个人很有工匠精神。", "", ["精神"], ["轻声"]),
    ("动作保护-认真的点", "天气的每个界面都可以点,所以你每个界面都要点,认真的点。", "", ["点"], ["认真地看"]),
    ("成语救回-取其精华", "这里还有个参考视频,不要忘了,你要聚集进化,聚集造破。", "", ["取其精华", "去其糟粕"], ["聚焦造破"]),
    ("专名救回-山谷管理", "对,那么现在还有个问题,就是这个山谷管理如果是很短的句子,它还会有bug。", "山谷Valley 项目复盘", ["山谷Valley"], ["山谷管理"]),
    ("短句不扩清单", "我们下午三点开会用 OAuth", "", ["3", "OAuth"], ["1.", "安排如下"]),
    ("胜例防退化-38张图", "太慢了,三十八张桌太慢了。", "生成了 38 张设计图，耗时太长", ["38", "图"], ["桌"]),
    ("胜例防退化-多个会话", "完成这个文件夹里的所有内容,允许分配多个绘画。", "", ["会话"], ["绘画"]),
    ("胜例防退化-5000字MSIX", "OK,照样是五千次,要写得非常刻骨铭心。刷新无效时限额,迁到微软并补打MSI Expo。", "", ["5000", "5 小时限额", "MSIX"], ["无签字"]),
    ("情绪词保留", "这设计稿太灾难了,你这画得太他妈丑了呀!", "", ["他妈"], []),
]


def main() -> int:
    sys.stdout.reconfigure(encoding="utf-8")
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", type=Path, default=Path(r"G:\build_cache\cargo-target\release\valley.exe"))
    ap.add_argument("--offline", action="store_true", help="只测忠实/本地层和词典召回，不调云端 API")
    args = ap.parse_args()
    if not args.exe.is_file():
        print(f"找不到可执行文件：{args.exe}")
        return 2

    proc = subprocess.Popen(
        [str(args.exe), "--pipeline", str(DATA)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        encoding="utf-8",
        creationflags=subprocess.CREATE_NO_WINDOW,
    )
    assert proc.stdin and proc.stdout
    passed = 0
    total_cost = 0.0
    try:
        for name, raw, screen, must, forbid in CASES:
            req = {"text": raw, "mode": "faithful" if args.offline else "deep", "screen": screen}
            proc.stdin.write(json.dumps(req, ensure_ascii=False) + "\n")
            proc.stdin.flush()
            resp = json.loads(proc.stdout.readline())
            out = resp["faithful"] if args.offline else resp.get("deep", resp["faithful"])
            usage = resp.get("usage") or {}
            total_cost += float(usage.get("cost_yuan") or 0.0)
            miss = [m for m in must if m not in out]
            bad = [f for f in forbid if f in out]
            ok = not miss and not bad
            if ok:
                passed += 1
            mark = "PASS" if ok else "FAIL"
            print(f"[{mark}] {name}: {out}")
            if not ok:
                print(f"       raw={raw} | terms={resp.get('terms')} | miss={miss} | forbid_hit={bad} | note={resp.get('note')}")
    finally:
        proc.stdin.close()
        proc.wait(timeout=30)

    print(f"\n结果：{passed}/{len(CASES)} 通过 | 估算花费：{total_cost:.5f} 元")
    return 0 if passed == len(CASES) else 1


if __name__ == "__main__":
    raise SystemExit(main())
