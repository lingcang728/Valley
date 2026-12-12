# 山谷 Valley 图标生成：一份标志几何，出深色、浅色底板和无底板标志。
# 缝隙用蒙版挖，不靠描底色，所以放在任何底色上都对。
import sys
from pathlib import Path
OUT = Path(sys.argv[1])

LEFT = "M3 187 C14 148 52 72 100 24 C118 4 150 2 168 22 C205 70 250 150 283 202 C292 216 299 226 306 232 C250 244 160 248 90 238 C40 232 -8 218 3 187 Z"
RIGHT = "M285 226 C303 176 336 102 378 50 C394 30 420 28 434 48 C450 70 468 104 472 128 C476 150 455 168 420 186 C370 210 322 222 285 226 Z"
W, H = 472, 245
SUNC, DEEP, SAGE, CREAM = "#EDB477", "#2D5A42", "#89AD8E", "#F6F0E6"
DEFS = f'''    <mask id="sunGap" maskUnits="userSpaceOnUse" x="-60" y="-60" width="600" height="400">
      <rect x="-60" y="-60" width="600" height="400" fill="#fff"/>
      <path d="{LEFT}" stroke="#000" stroke-width="34" stroke-linejoin="round"/>
      <path d="{RIGHT}" stroke="#000" stroke-width="34" stroke-linejoin="round"/>
    </mask>
    <mask id="ridgeGap" maskUnits="userSpaceOnUse" x="-60" y="-60" width="600" height="400">
      <rect x="-60" y="-60" width="600" height="400" fill="#fff"/>
      <path d="{RIGHT}" stroke="#000" stroke-width="12" stroke-linejoin="round"/>
    </mask>
    <clipPath id="aboveFloor"><rect x="0" y="-60" width="472" height="262"/></clipPath>'''


def mark(left, scale, cx=512, cy=512):
    tx, ty = cx - W / 2 * scale, cy - H / 2 * scale
    return f'''  <g transform="translate({tx:.1f} {ty:.1f}) scale({scale})">
    <g clip-path="url(#aboveFloor)"><circle cx="284" cy="200" r="136" fill="{SUNC}" mask="url(#sunGap)"/></g>
    <path fill="{left}" mask="url(#ridgeGap)" d="{LEFT}"/>
    <path fill="{SAGE}" d="{RIGHT}"/>
  </g>'''


NOTE = '  <!-- 山谷 Valley：两座山收成一个 V，太阳从谷里升起。2026-12-10 按品牌参考图定稿；由一份几何生成深色、浅色、无底板三种。 -->\n'
def svg(body, extra_defs="", vb="0 0 1024 1024"):
    return f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="{vb}">\n{NOTE}  <defs>\n{DEFS}\n{extra_defs}  </defs>\n{body}\n</svg>\n'

dark = svg(f'  <rect x="64" y="64" width="896" height="896" rx="200" fill="{DEEP}"/>\n' + mark(CREAM, 1.52, cy=520))
light = svg(f'''  <rect x="64" y="64" width="896" height="896" rx="200" fill="{CREAM}" filter="url(#lift)"/>
  <rect x="64.5" y="64.5" width="895" height="895" rx="199.5" fill="none" stroke="{DEEP}" stroke-opacity="0.08"/>
''' + mark(DEEP, 1.52, cy=520),
            f'    <filter id="lift" x="-20%" y="-20%" width="140%" height="150%"><feDropShadow dx="0" dy="14" stdDeviation="20" flood-color="{DEEP}" flood-opacity="0.14"/></filter>\n')
bare = svg(mark(DEEP, 1, cx=W / 2, cy=H / 2), vb=f"-6 -6 {W + 12} {H + 12}")
for name, s in (("valley-icon.svg", dark), ("valley-icon-light.svg", light), ("valley-mark.svg", bare)):
    (OUT / name).write_text(s, encoding="utf-8")
print("ok")
