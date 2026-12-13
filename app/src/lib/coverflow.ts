// 卡叠的摆位（纯函数）：给「这张卡离正中差几格」，返回它该怎么摆。
//
// - 正中（d = 0）立着正对人，左右紧邻各一张（d = ±1）侧转 46° 贴在两侧，三张全部 100% 不透明，
//   侧卡靠外层同色调遮罩（veil）拉出远近层次，绝不透出后卡字影。
// - 超过 ±1 格、靠近首尾相接缝（|d| = n / 2）的卡在过缝之前平滑淡到 0 并隐藏，
//   彻底消除 3 卡 / 4 卡翻卡时背面卡从左瞬移到右的闪跳，以及 4 卡时背面卡从侧卡底下露脚的问题。

export interface CoverPose {
  x: number
  y: number
  z: number
  rotate: number
  scale: number
  /** 0..1：|d| <= 1 时恒为 1（绝不半透明透字）；接近首尾接缝前平滑淡到 0 避免瞬移。 */
  opacity: number
  /** 是否可见并参与命中。 */
  visible: boolean
  zIndex: number
  /** 侧卡同色调暗化遮罩的不透明度（0 = 正中不暗化）。 */
  veil: number
}

const r2 = (v: number) => Math.round(v * 100) / 100
const r3 = (v: number) => Math.round(v * 1000) / 1000

const smoothstep = (edge0: number, edge1: number, x: number) => {
  if (edge1 <= edge0) return x >= edge1 ? 1 : 0
  const t = Math.max(0, Math.min(1, (x - edge0) / (edge1 - edge0)))
  return t * t * (3 - 2 * t)
}

/**
 * @param d     这张卡的下标减去当前位置（可以是小数，范围 [-n/2, n/2]）
 * @param width 卡片宽度，px
 * @param n     卡叠总张数（>= 3）
 */
export function coverPose(d: number, width: number, n = 3): CoverPose {
  const ad = Math.abs(d)
  const sign = d === 0 ? 0 : Math.sign(d)
  const near = Math.min(ad, 1)
  const beyond = Math.max(0, ad - 1)

  // 过接缝（n / 2）前完成淡出：
  // - 3 卡（接缝 1.5）：1.04 → 1.44 平滑淡到 0，过 1.5 时完全隐身，绝不瞬移。
  // - 4 卡（接缝 2.0）：1.08 → 1.62 平滑淡到 0，静止时 d = ±2 的第 4 张彻底隐藏，绝不露脚。
  const half = Math.max(1.5, n / 2)
  const fadeStart = n <= 3 ? 1.04 : 1.08
  const fadeEnd = Math.min(half - 0.06, 1.62)
  const opacity = ad <= fadeStart ? 1 : r3(1 - smoothstep(fadeStart, fadeEnd, ad))
  const visible = opacity > 0.005

  return {
    x: r2(sign * (near * width * 0.74 + beyond * width * 0.14)),
    y: 0,
    z: r2(-(near * 150 + beyond * 70)),
    rotate: r2(-sign * near * 46),
    scale: r2(1 - Math.min(ad, 2) * 0.04),
    opacity,
    visible,
    zIndex: 100 - Math.round(ad * 10),
    veil: r2(Math.min(0.86, near * 0.44 + beyond * 0.28)),
  }
}

/** 拖动的像素换算成走了几格：大约一张侧卡的偏移算一格。 */
export const pxPerCard = (width: number) => Math.max(80, width * 0.74)

/** 第 i 张离位置 pos 差几格，首尾相接，取最近的那条路。 */
export const offsetOf = (i: number, pos: number, n: number) => {
  if (n <= 0) return i - pos
  const d = i - pos
  return d - n * Math.round(d / n)
}

export const wrapIndex = (i: number, n: number) => (n > 0 ? ((i % n) + n) % n : 0)

/** One gesture produces one step. Trackpad inertia is a stream of decreasing deltas. */
export function wheelGesture() {
  let last = -Infinity
  let direction = 0
  let sum = 0
  let fired = false
  return (delta: number, time: number): -1 | 0 | 1 => {
    if (!delta || !Number.isFinite(delta)) return 0
    const sign = Math.sign(delta)
    if (time - last > 135 || sign !== direction) {
      sum = 0
      fired = false
    }
    direction = sign
    last = time
    sum += Math.abs(delta)
    if (fired || sum < 44) return 0
    fired = true
    return sign < 0 ? -1 : 1
  }
}

/** Exact critically damped solution, independent of display refresh rate. */
export function advanceSpring(pos: number, target: number, velocity: number, seconds: number) {
  const omega = 26
  const x = pos - target
  const b = velocity + omega * x
  const decay = Math.exp(-omega * seconds)
  return { pos: target + (x + b * seconds) * decay, vel: (velocity - omega * b * seconds) * decay }
}
