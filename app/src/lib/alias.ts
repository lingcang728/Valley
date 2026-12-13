// 确定性别名替换：识别原文上、润色之前做，不依赖模型。
// 拉丁词整词匹配、不分大小写、空格数不限；中文按子串；同一位置取最长；不做近似匹配。
// 高亮和替换共用这一个匹配器。

export interface AliasEntry {
  canonical: string
  aliases: string[]
}

export interface Segment {
  text: string
  /** 命中时：替换成的标准写法。 */
  hit?: string
  /** Desktop-only: opt-in sound-alike patch rather than exact spelling. */
  sound?: boolean
}

interface Pattern {
  re: RegExp
  canonical: string
}

const isWordChar = (c: string) => /[A-Za-z0-9]/.test(c)
const escape = (c: string) => c.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')

function compile(form: string, canonical: string): Pattern | null {
  const chars = [...form.trim()]
  if (!chars.length) return null
  let src = ''
  for (let i = 0; i < chars.length; i++) {
    const c = chars[i]
    if (/[\s\-_]/.test(c)) {
      // 连在一起的分隔符只写一次：空格、连字符、下划线都可有可无。
      if (!src.endsWith('[\\s\\-_]*')) src += '[\\s\\-_]*'
      continue
    }
    src += escape(c)
    const next = chars[i + 1]
    // 拉丁和汉字交界处，说话人可能多打或少打一个空格。
    if (next && !/[\s\-_]/.test(next) && /\p{Script=Han}/u.test(c) !== /\p{Script=Han}/u.test(next)) src += '\\s*'
  }
  const head = isWordChar(chars[0]) ? '(?<![A-Za-z0-9])' : ''
  const tail = isWordChar(chars[chars.length - 1]) ? '(?![A-Za-z0-9])' : ''
  return { re: new RegExp(head + src + tail, 'iuy'), canonical }
}

export function createMatcher(entries: AliasEntry[]) {
  const patterns: Pattern[] = []
  for (const e of entries) {
    for (const form of [e.canonical, ...e.aliases]) {
      const p = compile(form, e.canonical)
      if (p) patterns.push(p)
    }
  }

  function segment(text: string): Segment[] {
    const out: Segment[] = []
    let plain = ''
    let i = 0
    while (i < text.length) {
      let best: { len: number; canonical: string } | null = null
      for (const p of patterns) {
        p.re.lastIndex = i
        const m = p.re.exec(text)
        if (m && m[0].length > 0 && (!best || m[0].length > best.len)) best = { len: m[0].length, canonical: p.canonical }
      }
      if (best) {
        if (plain) out.push({ text: plain }), (plain = '')
        out.push({ text: text.slice(i, i + best.len), hit: best.canonical })
        i += best.len
      } else {
        plain += text[i]
        i++
      }
    }
    if (plain) out.push({ text: plain })
    return out
  }

  return {
    size: patterns.length,
    segment,
    replace: (text: string) => segment(text).map((s) => s.hit ?? s.text).join(''),
  }
}
