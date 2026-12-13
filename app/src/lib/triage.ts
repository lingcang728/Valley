// 内置示例词典分拣。
// 纯函数，不碰界面：浏览器里和命令行里跑的是同一份规则。

export type Pile = 'proper' | 'merge' | 'version' | 'review'

export const PILE_LABEL: Record<Pile, string> = {
  proper: '专名',
  merge: '同词多写法',
  version: '版本组合',
  review: '待确认',
}

export const PILE_ACTION: Record<Pile, string> = {
  proper: '设为已确认，可用于识别提示',
  merge: '合并成一条，其余写法变成别名',
  version: '拆成系列、版本、档位，转成版本语法',
  review: '进建议区，不自动生效',
}

export type Kind = '专名' | '域名' | '命令或文件' | '版本' | '系列或档位'

export interface VersionParts {
  series: string[]
  version: string[]
  tier: string[]
}

export interface TriageItem {
  id: string
  canonical: string
  aliases: string[]
  pile: Pile
  kind: Kind
  /** 为什么分到这一堆，给人看的一句话。 */
  reasons: string[]
  version?: VersionParts
  /** 疑似错字时，最像的那个词条。 */
  near?: string
}

export interface TriageResult {
  total: number
  distinct: number
  items: TriageItem[]
  counts: Record<Pile, number>
}

// 系列名和档位名用于拆分版本组合。
const SERIES = ['opus', 'sonnet', 'haiku', 'fable', 'claude', 'gemini', 'gpt', 'grok', 'deepseek', 'qwen', 'omni', 'glm', 'v4']
const TIERS = ['neon', 'luna', 'sol', 'carbon', 'flash', 'xhigh', 'max', 'pro', 'plus', 'lite', 'auto', 'live', 'mini', 'nano', 'terra', 'astra', 'hydrogen']
const KNOWN = new Set([...SERIES, ...TIERS])

/** 同一个词的判定：忽略大小写、空格、连字符和下划线。 */
export function normalize(term: string): string {
  return term.toLowerCase().replace(/[\s\-_]+/g, '')
}

const hasHan = (s: string) => /\p{Script=Han}/u.test(s)
const hasLatin = (s: string) => /[A-Za-z]/.test(s)
const isDomain = (s: string) => /^[a-z0-9-]+(\.[a-z0-9-]+)+$/i.test(s) && /\.[a-z]{2,}$/i.test(s) && !/^\.?[a-z]+\.md$/i.test(s)
const isCommandOrFile = (s: string) => /^[/.]/.test(s) || /\.(md|json|txt|exe)$/i.test(s)

/** 把 "opus4.8"、"5.5xhigh"、"DeepSeek-V4-Flash" 拆成词元。 */
export function tokens(term: string): string[] {
  return term
    .replace(/([A-Za-z])(\d)/g, '$1 $2')
    // "5.5xhigh" 拆开，"5x" 这种倍数不拆。
    .replace(/(\d)([A-Za-z]{2,})/g, '$1 $2')
    .split(/[\s\-_&+]+/)
    .filter(Boolean)
}

function versionParts(term: string): VersionParts | undefined {
  if (!/\d/.test(term)) return undefined
  const toks = tokens(term)
  // V4 这种写法本身就是版本号，合回一个词元。
  const parts: VersionParts = { series: [], version: [], tier: [] }
  let known = false
  for (let i = 0; i < toks.length; i++) {
    const t = toks[i]
    const low = t.toLowerCase()
    if (low === 'v' && /^\d/.test(toks[i + 1] ?? '')) {
      parts.version.push('V' + toks[++i])
    } else if (/^\d+(\.\d+)*x?$/.test(low)) {
      parts.version.push(t)
    } else if (SERIES.includes(low)) {
      parts.series.push(t)
      known = true
    } else if (TIERS.includes(low)) {
      parts.tier.push(t)
      known = true
    } else {
      parts.series.push(t)
    }
  }
  return known && parts.version.length > 0 ? parts : undefined
}

/** 编辑距离，相邻两字母对调算 1 步（SoundRealy ↔ SoundRelay）。 */
function editDistance(a: string, b: string): number {
  const d = Array.from({ length: a.length + 1 }, (_, i) => Array.from({ length: b.length + 1 }, (_, j) => (i === 0 ? j : j === 0 ? i : 0)))
  for (let i = 1; i <= a.length; i++) {
    for (let j = 1; j <= b.length; j++) {
      const cost = a[i - 1] === b[j - 1] ? 0 : 1
      d[i][j] = Math.min(d[i - 1][j] + 1, d[i][j - 1] + 1, d[i - 1][j - 1] + cost)
      if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) d[i][j] = Math.min(d[i][j], d[i - 2][j - 2] + 1)
    }
  }
  return d[a.length][b.length]
}

/** 有多少别的词条把它当词根用：SoundRelay 被 SoundRelay_trans 用到，SoundRealy 没有。 */
const support = (n: string, all: string[]) => all.filter((o) => normalize(o) !== n && normalize(o).includes(n)).length

/** 同组里挑标准写法：首字母大写、驼峰优先；"TibO" 这种结尾突然大写的往后排；平手取先出现的。 */
function pickCanonical(variants: string[]): string {
  const score = (s: string) => {
    let n = 0
    if (/^[A-Z\p{Script=Han}]/u.test(s)) n += 2
    if (/[a-z][A-Z][a-z]/.test(s)) n += 1
    if (/[a-z][A-Z]$/.test(s)) n -= 3
    if (/^[A-Z0-9\s]+$/.test(s) && s.length > 3) n -= 1
    if (/-/.test(s) && variants.some((v) => v !== s && !/-/.test(v) && /\s/.test(v))) n -= 1
    return n
  }
  return [...variants].sort((a, b) => score(b) - score(a))[0]
}

function reviewReasons(term: string, all: string[]): { reasons: string[]; near?: string } {
  const reasons: string[] = []
  let near: string | undefined
  const latinOnly = /^[A-Za-z]+$/.test(term)

  if (latinOnly && term.length <= 3) reasons.push('3 个字母以内的拉丁词，容易误命中普通文本')
  if (/^[^\p{L}\p{N}]*$|[\\]$/u.test(term) || /\p{Extended_Pictographic}/u.test(term)) reasons.push('含奇怪字符，像误录')
  if (hasLatin(term) && !hasHan(term)) {
    const toks = term.split(/\s+/)
    if (toks.length > 1 && toks.every((t) => t.length <= 2)) reasons.push('由碎片组成，像没听全的词')
  }
  if (hasHan(term) && !hasLatin(term) && !/\d/.test(term) && [...term].length <= 2) {
    reasons.push('两字中文词：可能是普通词，也可能是人名或产品名')
  }

  // 疑似错字：和另一条只差一个字母或一次对调；或是另一条掐掉词尾的残缺写法。
  if (hasLatin(term) && !hasHan(term)) {
    const n = normalize(term)
    for (const other of all) {
      const m = normalize(other)
      if (m === n) continue
      if (n.length >= 5 && m.length >= 5 && editDistance(n, m) === 1 && !m.startsWith(n) && !n.startsWith(m)) {
        // 两条里被别的词条当词根用得多的那条算对的；打平就两条都送去确认。
        if (support(n, all) > support(m, all)) continue
        near = other
        reasons.push(`和「${other}」只差一个字母，疑似错字`)
        break
      }
      // subag → Subagent 算残缺；Grok → GrokBot 是合法的派生名，不算。
      const rest = m.slice(n.length)
      if (n.length >= 4 && m.startsWith(n) && !other.includes('.') && /^[a-z]{1,3}$/.test(rest) && !/[A-Z]/.test(other.slice(term.length))) {
        near = other
        reasons.push(`像「${other}」被掐掉了词尾`)
        break
      }
    }
  }
  return { reasons, near }
}

export function triage(terms: string[]): TriageResult {
  // 1. 按归一写法分组，保留出现顺序。
  const groups = new Map<string, string[]>()
  for (const t of terms) {
    const k = normalize(t)
    const g = groups.get(k)
    if (g) {
      if (!g.includes(t)) g.push(t)
    } else groups.set(k, [t])
  }

  const canonicals = [...groups.values()].map(pickCanonical)
  const items: TriageItem[] = []

  for (const [key, variants] of groups) {
    const canonical = pickCanonical(variants)
    const aliases = variants.filter((v) => v !== canonical)
    const version = versionParts(canonical)
    const isSeriesWord = tokens(canonical).every((t) => KNOWN.has(t.toLowerCase())) || KNOWN.has(key)
    const kind: Kind = isDomain(canonical) ? '域名' : isCommandOrFile(canonical) ? '命令或文件' : version ? '版本' : isSeriesWord ? '系列或档位' : '专名'
    const reasons: string[] = []
    let pile: Pile
    let near: string | undefined

    if (variants.length > 1) {
      pile = 'merge'
      reasons.push(`${variants.length} 种写法只差大小写、空格或连字符`)
      if (version) reasons.push('合并后按版本语法处理')
    } else if (version) {
      pile = 'version'
      reasons.push('带数字的型号组合')
    } else {
      const r = kind === '专名' || kind === '系列或档位' ? reviewReasons(canonical, canonicals) : { reasons: [] as string[] }
      if (r.reasons.length) {
        pile = 'review'
        reasons.push(...r.reasons)
        near = r.near
      } else {
        pile = 'proper'
        reasons.push(kind === '专名' ? '没有发现问题' : kind === '系列或档位' ? '系列或档位名，进公共词库，版本数字按语法拼' : `识别为${kind}`)
      }
    }
    items.push({ id: key, canonical, aliases, pile, kind, reasons, version, near })
  }

  const counts = { proper: 0, merge: 0, version: 0, review: 0 } as Record<Pile, number>
  for (const it of items) counts[it.pile]++
  return { total: terms.length, distinct: items.length, items, counts }
}

export { KNOWN as KNOWN_VERSION_WORDS }

export interface StoredAliasEntry {
  canonical: string
  aliases: string[]
}

/** 从后端已保存的个人词典和分拣决定重建界面视图，绝不覆盖用户已有词条与别名。 */
export function itemsFromStored(
  entries: StoredAliasEntry[],
  accept: Record<string, boolean> = {},
): TriageItem[] {
  const merged = new Map<string, { canonical: string; aliases: string[] }>()
  for (const raw of entries) {
    const canonical = raw.canonical.trim()
    if (!canonical) continue
    const id = normalize(canonical)
    if (!id) continue
    let bucket = merged.get(id)
    if (!bucket) {
      bucket = { canonical, aliases: [] }
      merged.set(id, bucket)
    } else if (bucket.canonical !== canonical && !bucket.aliases.includes(canonical)) {
      bucket.aliases.push(canonical)
    }
    for (const a of raw.aliases ?? []) {
      const alias = a.trim()
      if (!alias || alias === bucket.canonical || bucket.aliases.includes(alias)) continue
      bucket.aliases.push(alias)
    }
  }
  const terms: string[] = []
  for (const [id, bucket] of merged) {
    terms.push(bucket.canonical)
    for (const a of bucket.aliases) {
      if (normalize(a) === id) terms.push(a)
    }
  }
  for (const rawKey of Object.keys(accept)) {
    const id = normalize(rawKey)
    if (!id || merged.has(id)) continue
    terms.push(rawKey)
  }
  const triaged = triage(terms)
  return triaged.items.map((it) => {
    const saved = merged.get(it.id)
    if (!saved) {
      return { ...it, pile: 'review' as const }
    }
    const aliases = Array.from(new Set([it.canonical, ...it.aliases, ...saved.aliases].filter((a) => a !== saved.canonical)))
    const pile = it.id in accept ? ('review' as const) : it.pile === 'review' ? ('proper' as const) : it.pile
    return { ...it, canonical: saved.canonical, aliases, pile }
  })
}
