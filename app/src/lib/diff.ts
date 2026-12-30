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
const ONLY_NUM = /^[\d\s.%:：/\\+-]+$/
const HAS_ASCII_LETTER = /[A-Za-z]/
const SINGLE_ASCII_LETTER = /^[A-Za-z]$/
const ONLY_HAN = /^[\u3400-\u9FFF]+$/

const STOPWORDS = new Set([
  '的', '地', '得', '了', '着', '过', '吗', '嘛', '吧', '呢', '啊', '呀', '哦', '嗯', '呃', '哈', '哇',
  '这', '那', '这个', '那个', '这些', '那些', '这样', '那样', '这里', '那里', '一个', '一种', '一下', '一些',
  '就是', '然后', '因为', '所以', '但是', '不过', '还是', '或者', '而且', '如果', '虽然', '其实', '比如',
  '什么', '怎么', '为什么', '可以', '没有', '不是', '不会', '不要', '不能', '自己', '我们', '你们', '他们',
  '觉得', '感觉', '应该', '可能', '比较', '有点', '非常', '特别', '已经', '现在', '之前', '以后', '时候',
  '好吧', '好的', '行吧', '对吧', '是吧', '还有', '也是', '都是', '就是说', '两个', '三个',
])

function isNoisyPair(wrong: string, right: string): boolean {
  if (!wrong || !right || wrong === right) return true
  if (ONLY_PUNCT.test(wrong) || ONLY_PUNCT.test(right)) return true
  if (ONLY_NUM.test(wrong) && ONLY_NUM.test(right)) return true
  if (STOPWORDS.has(wrong) || STOPWORDS.has(right)) return true
  if (SINGLE_ASCII_LETTER.test(wrong) || SINGLE_ASCII_LETTER.test(right)) return true
  const hasEn = HAS_ASCII_LETTER.test(wrong) || HAS_ASCII_LETTER.test(right)
  if (!hasEn) {
    // 纯中文单字替换（如 两→三、有→在）或长度悬殊（整句改写）绝不作为词典替换候选。
    if (ONLY_HAN.test(wrong) && wrong.length < 2) return true
    if (ONLY_HAN.test(right) && right.length < 2) return true
    if (wrong.length > 8 || right.length > 8) return true
    if (Math.abs(wrong.length - right.length) > 3) return true
  } else {
    if (wrong.length > 20 || right.length > 20) return true
  }
  return false
}

/**
 * 从山谷原文与 Typeless 参考稿的 LCS 对齐锚点中提取同位置替换片段（最多 6 组）。
 * 只配对两个锚点之间「双方皆有改动」的对应区间，纯增删绝不导致后续碎片错位配对；
 * 同时过滤常见虚词、单汉字替换和长句改写，避免把「这个→的」这类脏词预填进收词框。
 */
export function learnCandidates(left: string, right: string): WordCandidate[] {
  if (!left || !right || left === right) return []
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
  if (!n || !m || n > 420 || m > 420) return []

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

  // 收集对齐的公共锚点对 (ai, bj)，加上结尾哨兵 (n, m)
  const anchors: Array<[number, number]> = []
  let i = 0
  let j = 0
  while (i < n && j < m) {
    if (aNorm[i] === bNorm[j]) {
      anchors.push([i, j])
      i++
      j++
    } else if (dp[(i + 1) * stride + j] >= dp[i * stride + j + 1]) {
      i++
    } else {
      j++
    }
  }
  anchors.push([n, m])

  const sliceText = (all: string[], idxs: number[], start: number, end: number) =>
    all.slice(idxs[start], idxs[end - 1] + 1).join('').replace(EDGE_PUNCT, '').trim()

  const out: WordCandidate[] = []
  const seen = new Set<string>()
  let prevA = 0
  let prevB = 0
  for (const [ai, bj] of anchors) {
    if (ai > prevA && bj > prevB) {
      const wrong = sliceText(aAll, aIdx, prevA, ai)
      const rightWord = sliceText(bAll, bIdx, prevB, bj)
      if (!isNoisyPair(wrong, rightWord)) {
        const key = wrong + '\u0000' + rightWord
        if (!seen.has(key)) {
          seen.add(key)
          out.push({ wrong, right: rightWord })
          if (out.length >= 6) break
        }
      }
    }
    prevA = ai + 1
    prevB = bj + 1
  }
  return out
}
