/** 轻量双稿差异切片：标出山谷与 Typeless 参考稿中彼此独有的片段，供历史页视觉聚焦。 */
export interface DiffPart {
  text: string
  changed: boolean
}

const isIgnorable = (ch: string) => /[\s，。！？、；：,.!?;:"'“”‘’（）()【】\[\]—…·\-]/.test(ch)

function tokenize(text: string): string[] {
  const out: string[] = []
  let buf = ''
  for (const ch of text) {
    if (/[A-Za-z0-9._-]/.test(ch)) {
      buf += ch
    } else {
      if (buf) {
        out.push(buf)
        buf = ''
      }
      out.push(ch)
    }
  }
  if (buf) out.push(buf)
  return out
}

function merge(parts: DiffPart[]): DiffPart[] {
  const out: DiffPart[] = []
  for (const p of parts) {
    if (!p.text) continue
    const prev = out[out.length - 1]
    if (prev && prev.changed === p.changed) prev.text += p.text
    else out.push({ ...p })
  }
  return out
}

/** 返回（左侧高亮切片，右侧高亮切片）。超过 420 个词元时退回纯文本避免卡顿。 */
export function diffPair(left: string, right: string): [DiffPart[], DiffPart[]] {
  const aAll = tokenize(left)
  const bAll = tokenize(right)
  const aIdx: number[] = []
  const bIdx: number[] = []
  const aNorm: string[] = []
  const bNorm: string[] = []
  for (let i = 0; i < aAll.length; i++) {
    if (!isIgnorable(aAll[i])) {
      aIdx.push(i)
      aNorm.push(aAll[i].toLowerCase())
    }
  }
  for (let i = 0; i < bAll.length; i++) {
    if (!isIgnorable(bAll[i])) {
      bIdx.push(i)
      bNorm.push(bAll[i].toLowerCase())
    }
  }
  const n = aNorm.length
  const m = bNorm.length
  if (!n || !m || n > 420 || m > 420) {
    return [[{ text: left, changed: false }], [{ text: right, changed: false }]]
  }

  const dp = new Uint16Array((n + 1) * (m + 1))
  const stride = m + 1
  for (let i = n - 1; i >= 0; i--) {
    const row = i * stride
    const next = (i + 1) * stride
    const ai = aNorm[i]
    for (let j = m - 1; j >= 0; j--) {
      dp[row + j] = ai === bNorm[j] ? dp[next + j + 1] + 1 : Math.max(dp[next + j], dp[row + j + 1])
    }
  }

  const aKeep = new Uint8Array(aAll.length)
  const bKeep = new Uint8Array(bAll.length)
  let i = 0
  let j = 0
  while (i < n && j < m) {
    if (aNorm[i] === bNorm[j]) {
      aKeep[aIdx[i]] = 1
      bKeep[bIdx[j]] = 1
      i++
      j++
    } else if (dp[(i + 1) * stride + j] >= dp[i * stride + j + 1]) {
      i++
    } else {
      j++
    }
  }

  const build = (tokens: string[], keep: Uint8Array): DiffPart[] =>
    merge(tokens.map((text, idx) => ({ text, changed: !isIgnorable(text) && !keep[idx] })))

  return [build(aAll, aKeep), build(bAll, bKeep)]
}

export interface WordCandidate {
  wrong: string
  right: string
}

const EDGE_PUNCT = /^[\s，。！？、；：,.!?;:"'“”‘’（）()【】\[\]—…·-]+|[\s，。！？、；：,.!?;:"'“”‘’（）()【】\[\]—…·-]+$/g
const ONLY_PUNCT = /^[\s\p{P}]+$/u

/**
 * 从山谷原文与 Typeless 参考稿的差异里提取可一键收入的短替换片段（≤16 字，最多 6 组）。
 * 只配对两侧的 changed 片段，忽略标点/空白差异，供历史页「收词」胶囊直接填入。
 */
export function learnCandidates(left: string, right: string): WordCandidate[] {
  if (!left || !right || left === right) return []
  const [lp, rp] = diffPair(left, right)
  const clean = (parts: DiffPart[]) =>
    parts.filter(p => p.changed).map(p => p.text.replace(EDGE_PUNCT, '').trim()).filter(s => s && s.length <= 16 && !ONLY_PUNCT.test(s))
  const lc = clean(lp)
  const rc = clean(rp)
  const out: WordCandidate[] = []
  const seen = new Set<string>()
  for (let i = 0; i < Math.min(lc.length, rc.length); i++) {
    const wrong = lc[i]
    const rightWord = rc[i]
    if (wrong === rightWord) continue
    const key = wrong + '\u0000' + rightWord
    if (seen.has(key)) continue
    seen.add(key)
    out.push({ wrong, right: rightWord })
    if (out.length >= 6) break
  }
  return out
}
