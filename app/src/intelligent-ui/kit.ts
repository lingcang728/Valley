// 这套渲染从 Taplog（MIT）搬来，原来依赖它的动效、形状、图标几个模块；这里只留真正用到的几样。
import { icons } from 'lucide'

export const reduced = () => matchMedia('(prefers-reduced-motion: reduce)').matches

/** 从 0 走到 1，返回怎么停下。 */
export function run(each: (k: number) => void, ms = 420): () => void {
  const t0 = performance.now()
  let id = 0
  const step = () => {
    const t = Math.min(1, (performance.now() - t0) / ms)
    each(1 - (1 - t) ** 4)
    if (t < 1) id = requestAnimationFrame(step)
  }
  id = requestAnimationFrame(step)
  return () => cancelAnimationFrame(id)
}

/** 圆角往里缩几像素时半径要乘多少；山谷用普通圆角，就是 1。 */
export const cornerInset = () => 1

const STEPS = 16
const CURVE = Array.from({ length: STEPS + 1 }, (_, i) => {
  const a = ((i / STEPS) * Math.PI) / 2
  const p = 2 / 2 ** 1.4
  return [Math.sin(a) ** p, Math.cos(a) ** p]
})

/** 圆角矩形，弯的地方从直边慢慢过渡。 */
export function smoothPath(x: number, y: number, w: number, h: number, rx: number, ry = rx): string {
  rx = Math.max(0, Math.min(rx, w / 2))
  ry = Math.max(0, Math.min(ry, h / 2))
  const corner = (cx: number, cy: number, sx: number, sy: number, back: boolean) =>
    (back ? [...CURVE].reverse() : CURVE).map(([u, v]) => `${(cx + sx * rx * u).toFixed(2)},${(cy + sy * ry * v).toFixed(2)}`)
  return `M${[
    ...corner(x + w - rx, y + ry, 1, -1, false),
    ...corner(x + w - rx, y + h - ry, 1, 1, true),
    ...corner(x + rx, y + h - ry, -1, 1, false),
    ...corner(x + rx, y + ry, -1, -1, true),
  ].join('L')}Z`
}

type Node = [string, Record<string, string | number>][]
const find = (name: string): Node | undefined =>
  (icons as unknown as Record<string, Node>)[name.split('-').filter(Boolean).map((p) => p[0].toUpperCase() + p.slice(1)).join('')]

/** 图标在 24×24 格子里的笔画，放进图里用。 */
export const iconInner = (name: string): string =>
  (find(name) ?? []).map(([tag, attrs]) => `<${tag} ${Object.entries(attrs).map(([k, v]) => `${k}="${v}"`).join(' ')}/>`).join('')

export const iconSvg = (name: string, cls = ''): string =>
  find(name) ? `<svg class="i ${cls}" viewBox="0 0 24 24" aria-hidden="true">${iconInner(name)}</svg>` : ''
