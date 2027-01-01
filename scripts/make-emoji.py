"""把 Unicode 官方的 emoji-test.txt 整理成键盘用的表情表。
用法：python -I scripts/make-emoji.py <emoji-test.txt>   来源：https://unicode.org/Public/emoji/latest/emoji-test.txt
一行一类：类名，然后是空格隔开的表情；有肤色的写成「原样|肤色1|肤色2…」。
"""
import re, sys
from pathlib import Path

OUT = Path(__file__).resolve().parent.parent / "android/app/src/main/assets/emoji.txt"
TABS = ["笑脸", "心情", "手势", "人物", "动物", "吃喝", "活动", "出行", "东西", "符号", "国旗"]
GROUPS = {"Animals & Nature": "动物", "Food & Drink": "吃喝", "Travel & Places": "出行", "Activities": "活动", "Objects": "东西", "Symbols": "符号", "Flags": "国旗"}


def tab(group, sub):
    if group == "Smileys & Emotion":
        return "心情" if sub in ("heart", "emotion") else "笑脸"
    if group == "People & Body":
        return "手势" if sub.startswith("hand") or sub == "body-parts" else "人物"
    return GROUPS[group]


tabs, bases, toned, version, group, sub, total = {t: [] for t in TABS}, {}, [], "", "", "", 0
for line in Path(sys.argv[1]).read_text("utf-8").splitlines():
    if m := re.match(r"# (Version|group|subgroup): (.+)", line):
        if m[1] == "Version": version = m[2]
        elif m[1] == "group": group = m[2]
        else: sub = m[2]
    elif "; fully-qualified" in line:
        total += 1
        emoji = "".join(chr(int(h, 16)) for h in line.split(";")[0].split())
        name = re.search(r" E\d+\.\d+ (.+)$", line)[1]
        # 肤色只差在名字里的「… skin tone」，去掉就是原样的名字。
        plain = re.sub(r"(, )?(medium-light|medium-dark|light|medium|dark) skin tone", "", name)
        plain = re.sub(r":\s*$", "", plain).replace(": , ", ": ")
        if plain == name:
            bases[name] = [emoji]
            tabs[tab(group, sub)].append(bases[name])
        else:
            toned.append((plain, emoji))
for plain, emoji in toned:
    # 两个人肤色不同的，原样没写「person, person」。
    bases[plain if plain in bases else plain.split(":")[0]].append(emoji)
odd = [v[0] for v in bases.values() if (len(v) - 1) % 5]
assert not odd, f"肤色凑不满一行：{odd}"
assert sum(len(v) for v in bases.values()) == total
OUT.write_text(f"# Unicode Emoji {version}, © Unicode, Inc., https://www.unicode.org/license.txt\n" + "".join(t + " " + " ".join("|".join(v) for v in tabs[t]) + "\n" for t in TABS), "utf-8", newline="\n")
print(version, total, {t: len(v) for t, v in tabs.items()}, OUT.stat().st_size)
