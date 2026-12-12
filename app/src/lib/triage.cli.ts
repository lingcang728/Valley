// 命令行跑一遍分拣，打印每一堆，方便和 plan.md 9.2 的体检数字对账。
import { readFileSync } from 'node:fs'
import { PILE_LABEL, triage, type Pile } from './triage.ts'

const data = JSON.parse(readFileSync(new URL('../data/typeless-dictionary.json', import.meta.url), 'utf8'))
const r = triage(data.entries.map((e: { term: string }) => e.term))

console.log(`原始 ${r.total} 条，归一后 ${r.distinct} 条`)
for (const pile of ['proper', 'merge', 'version', 'review'] as Pile[]) {
  const list = r.items.filter((i) => i.pile === pile)
  console.log(`\n== ${PILE_LABEL[pile]}  ${list.length}`)
  for (const i of list) {
    const extra = [
      i.aliases.length ? `别名 ${i.aliases.join(' / ')}` : '',
      i.version ? `系列[${i.version.series.join(' ')}] 版本[${i.version.version.join(' ')}] 档位[${i.version.tier.join(' ')}]` : '',
      pile === 'review' || pile === 'proper' && i.kind !== '专名' ? i.reasons.join('；') : '',
    ].filter(Boolean).join('  ')
    console.log(`  ${i.canonical}${extra ? '  ·  ' + extra : ''}`)
  }
}
