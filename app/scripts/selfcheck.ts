// 词典分拣、卡叠手势和配置的回归检查：pnpm check（别名替换在 Rust 单测里）
import { WaveEnvelope, WaveHistory } from '../src/capsule/wave.ts'
import assert from 'node:assert/strict'
import { advanceSpring, coverPose, offsetOf, wheelGesture } from '../src/lib/coverflow.ts'
import { readFileSync } from 'node:fs'
import { triage } from '../src/lib/triage.ts'
import { learnCandidates } from '../src/lib/diff.ts'

const d = JSON.parse(readFileSync(new URL('../src/data/typeless-dictionary.json', import.meta.url), 'utf8'))
const r = triage(d.entries.map((e: { term: string }) => e.term))
let fail = 0
// 别名替换的回归用例在 Rust：dict.rs alias_matches_selfcheck_cases。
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

// 双录差异一键收词候选：同音误听、中英混排取短片段；相同文本和无意义标点不给候选。
assert.deepEqual(learnCandidates('重要是无钱字，要写得非常刻苦迷信', '照样是 5000 字，要写得非常刻骨铭心'), [
  { wrong: '重要', right: '照样' },
  { wrong: '无钱', right: '5000' },
  { wrong: '苦迷信', right: '骨铭心' },
])
// 超过 16 字的整段替换不塞进快捷胶囊，留给输入框手动填写。
assert.deepEqual(learnCandidates('完全一样的一句话', '完全一样的一句话'), [])
assert.deepEqual(learnCandidates('', '任意'), [])
assert.deepEqual(learnCandidates('你好，世界', '你好世界'), [])
console.log('PASS 双录差异一键收词候选提取')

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
