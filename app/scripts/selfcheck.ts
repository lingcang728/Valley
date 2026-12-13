// 词典分拣与别名替换的回归检查：pnpm check
import { WaveEnvelope, WaveHistory } from '../src/capsule/wave.ts'
import assert from 'node:assert/strict'
import { advanceSpring, coverPose, offsetOf, wheelGesture } from '../src/lib/coverflow.ts'
import { readFileSync } from 'node:fs'
import { createMatcher } from '../src/lib/alias.ts'
import { itemsFromStored, triage } from '../src/lib/triage.ts'

const d = JSON.parse(readFileSync(new URL('../src/data/starter-dictionary.json', import.meta.url), 'utf8'))
const r = triage(d.entries.map((e: { term: string }) => e.term))
const m = createMatcher(r.items.filter((i) => i.pile !== 'review'))

const cases: [string, string][] = [
  ['使用 type script 和 git hub', '使用 TypeScript 和 GitHub'],
  ['打开 nuget，安装 deepseek-v4 flash', '打开 NuGet，安装 DeepSeek-V4-Flash'],
  ['API 和 pipeline 不该命中 pi，tauri 应该改成 Tauri', 'API 和 pipeline 不该命中 pi，Tauri 应该改成 Tauri'],
  ['visual studio 要整体命中，visual studioX 不该命中', 'Visual Studio 要整体命中，visual studioX 不该命中'],
]
let fail = 0
for (const [input, want] of cases) {
  const got = m.replace(input)
  const ok = got === want
  if (!ok) fail++
  console.log(`${ok ? 'PASS' : 'FAIL'}  ${input}\n      → ${got}${ok ? '' : `\n  期望 ${want}`}`)
}
const customMatcher = createMatcher([
  { canonical: '示例 项目', aliases: [] },
  { canonical: 'Sample_Output', aliases: [] },
])
assert.equal(customMatcher.replace('示例项目 和 sample_output 都要命中'), '示例 项目 和 Sample_Output 都要命中')
const expect = { distinct: 13, review: 1 }
console.log(`\n分拣：原始 ${r.total}，归一后 ${r.distinct}（期望 ${expect.distinct}），`, r.counts)
if (r.distinct !== expect.distinct) fail++
assert.equal(r.counts.review, expect.review)
const restored = itemsFromStored(
  [
    { canonical: 'CloudAtlas', aliases: [] },
    { canonical: 'CloudAtlas', aliases: ['Cloud Atlas', 'cloudatles'] },
    { canonical: 'Luna', aliases: ['luna'] },
    { canonical: 'SQL', aliases: [] },
  ],
  { glm: false, 噱头: false },
)
const cloud = restored.find((it) => it.id === 'cloudatlas')
assert.ok(cloud && cloud.pile === 'merge' && cloud.aliases.includes('cloudatles') && cloud.aliases.includes('Cloud Atlas'))
assert.equal(restored.find((it) => it.id === 'sql')?.pile, 'proper')
assert.equal(restored.find((it) => it.id === 'glm')?.pile, 'review')
assert.equal(restored.find((it) => it.id === '噱头')?.pile, 'review')
assert.equal(restored.some((it) => it.canonical === 'NuGet'), false)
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
console.log('PASS 示例词典分拣、滚轮惯性、反向打断、不同刷新率吸附与接缝隐藏')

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

const wave = new WaveHistory()
for (let i = 0; i < 30_000; ++i) {
  const now = i * 40
  const quiet = i % 2 === 0
  wave.push(quiet ? 0.12 : 0.82, now)
  for (const radius of [2, 10]) {
    assert.equal(wave.height(0, radius, now) < 0.3, quiet)
    if (i) assert.equal(wave.height(1, radius, now) < 0.3, !quiet)
  }
}
assert.equal(wave.height(0, 10, 1_200_300), 0.12)
wave.push(0.9, 1_200_500)
assert.equal(wave.height(1, 10, 1_200_500), 0.12)
assert.ok(wave.height(0, 10, 1_200_500) > 0.85)
wave.push(NaN, 1_200_540)
assert.equal(wave.height(0, 10, 1_200_540), 0.12)
console.log('PASS  悬浮球和胶囊 20 分钟模拟音量、断流衰减、恢复')
const envelope = new WaveEnvelope()
const filtered = new WaveHistory()
let lastHeight = 0.12
let largestJump = 0
for (let i = 0; i < 30_000; i++) {
  const now = i * 40
  const raw = i % 2 === 0 ? 0.12 : 0.82
  filtered.push(envelope.push(raw, now), now)
  const center = filtered.smoothHeight(0, 10, now)
  largestJump = Math.max(largestJump, Math.abs(center - lastHeight))
  lastHeight = center
  assert.ok(center >= 0.12 && center <= 1)
}
assert.ok(largestJump < 0.32)
assert.equal(filtered.smoothHeight(0, 3, 1_200_500), 0.12)
const pulse = new WaveEnvelope()
const pulseLevels = [0.12, 0.12, 0.9, 0.9, 0.9, 0.1, 0.1, 0.1].map((v, i) => pulse.push(v, i * 40))
assert.ok(pulseLevels[1] < 0.07 && pulseLevels[2] > 0.42 && pulseLevels[4] > 0.75)
assert.ok(pulseLevels[5] > pulseLevels[6] && pulseLevels[6] > pulseLevels[7] && pulseLevels[7] < 0.36)
assert.ok(pulse.push(0, 1000) < 0.01)
console.log('PASS  20 分钟抖动抑制、弱声、起音、回落、断流恢复')
process.exit(fail ? 1 : 0)
