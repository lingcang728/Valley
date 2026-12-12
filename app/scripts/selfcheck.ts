// 词典分拣与别名替换的回归检查：pnpm check
import assert from 'node:assert/strict'
import { advanceSpring, coverPose, offsetOf, wheelGesture } from '../src/lib/coverflow.ts'
import { readFileSync } from 'node:fs'
import { createMatcher } from '../src/lib/alias.ts'
import { triage } from '../src/lib/triage.ts'

const d = JSON.parse(readFileSync(new URL('../src/data/typeless-dictionary.json', import.meta.url), 'utf8'))
const r = triage(d.entries.map((e: { term: string }) => e.term))
const m = createMatcher(r.items.filter((i) => i.pile !== 'review'))

const cases: [string, string][] = [
  ['用 grok build 跑一下，再看 supergrok 和 vibe coding', '用 GrokBuild 跑一下，再看 SuperGrok 和 vibecoding'],
  ['打开 b站 看 tibo 的视频，顺便问 deepseek-v4 flash', '打开 B站 看 Tibo 的视频，顺便问 DeepSeek-V4-Flash'],
  ['API 和 pipeline 不该命中 pi，typeless 应该改成 Typeless', 'API 和 pipeline 不该命中 pi，Typeless 应该改成 Typeless'],
  ['微信Clawbot 和 viorelay_trans 都要命中', '微信 Clawbot 和 VioRelay_trans 都要命中'],
  ['claude code 要整体命中，claudecodex 不该命中', 'Claude Code 要整体命中，claudecodex 不该命中'],
]
let fail = 0
for (const [input, want] of cases) {
  const got = m.replace(input)
  const ok = got === want
  if (!ok) fail++
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${input}\n      → ${got}${ok ? '' : `\n  期望 ${want}`}`)
}
const expect = { distinct: 234, review: r.counts.review }
console.log(`\n分拣：原始 ${r.total}，归一后 ${r.distinct}（期望 ${expect.distinct}），`, r.counts)
if (r.distinct !== expect.distinct) fail++
assert.equal(r.counts.review, 58)
const consume = wheelGesture()
assert.deepEqual([12, 15, 22, 71, 39, 12, 3].map((d, i) => consume(d, i * 12)), [0, 0, 1, 0, 0, 0, 0])
assert.equal(consume(-70, 100), -1)
assert.equal(consume(-70, 320), -1)
for (const n of [3, 4]) {
  for (const fps of [30, 60, 120, 165]) {
    let pos = 0, vel = 0
    for (let frame = 0; frame < fps; frame++) {
      const next = advanceSpring(pos, 1, vel, 1 / fps)
      assert.ok(next.pos >= pos && next.pos <= 1)
      pos = next.pos
      vel = next.vel
    }
    assert.ok(Math.abs(1 - pos) < 0.0001)
  }
  for (const sign of [-1, 1]) {
    const pose = coverPose(offsetOf(0, n / 2 + sign * .001, n), 614, n)
    assert.equal(pose.visible, false)
  }
}
console.log('PASS 58 条分拣、滚轮惯性、反向打断、不同刷新率吸附与接缝隐藏')

// 不创建窗口或写真实配置。模拟三张卡同时加载、慢读取和连续切换模式。
const { DEFAULT_CONFIG, loadConfig, patchConfig } = await import('../src/lib/config.ts')
let reads = 0
let copies = 0
let persisted = { ...DEFAULT_CONFIG }
const initial = Promise.withResolvers<typeof persisted>()
const sequence: string[] = []
let writing = false
Object.assign(globalThis, {
  localStorage: { setItem: () => { copies++ } },
  window: { __TAURI_INTERNALS__: {
    async invoke(cmd: string, args: { patch: Partial<typeof persisted> }) {
      if (cmd === 'get_config') return ++reads === 1 ? initial.promise : persisted
      assert.equal(cmd, 'set_config')
      assert.equal(writing, false)
      writing = true
      await Promise.resolve()
      persisted = { ...persisted, ...args.patch }
      sequence.push(persisted.mode)
      writing = false
      return persisted
    },
  } },
})
const firstReads = [loadConfig(), loadConfig(), loadConfig()]
assert.equal(reads, 1)
await Promise.all([patchConfig({ mode: 'tidy' }), patchConfig({ mode: 'faithful' })])
assert.deepEqual(sequence, ['tidy', 'faithful'])
initial.resolve({ ...DEFAULT_CONFIG, mode: 'deep' })
for (const cfg of await Promise.all(firstReads)) assert.equal(cfg.mode, 'faithful')
assert.equal(copies, 2)
console.log('PASS 三卡并发读取一次、按序保存、过期读取不回滚、不重复写副本')
process.exit(fail ? 1 : 0)
