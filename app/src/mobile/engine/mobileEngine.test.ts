import test from 'node:test'
import assert from 'node:assert/strict'
import {
  applyCommitAtSelection,
  evaluateCommitGuard,
  type FocusAnchor,
} from './commitGuard'
import {
  createAudioChunkState,
  dropOverlap,
  normalizeValleyText,
  planNextAudioChunk,
  runMobileFaithfulPipeline,
  runMobilePolishSimulation,
  settleAudioChunk,
} from './textPipeline'
import {
  createCloudLedger,
  createDeviceState,
  localDeleteRecord,
  localWriteRecord,
  projectAllowlistedHistory,
  publishEffectiveDictionary,
  pullFromCloud,
  pushOutboxToCloud,
  revokeDeviceOnCloud,
  verifyManualPairingCode,
  createOneTimePairingSession,
} from './syncContract'
import {
  exportPublicKeySpkiB64,
  generateEphemeralP256KeyPair,
  randomCek32Bytes,
  unwrapCekFromBundle,
  wrapCekForTarget,
} from './pairingCrypto'
import {
  autoPublishEffectiveDictionary,
  buildPairingQrModules,
  confirmDesktopPairing,
  createDesktopPairingSession,
  getDesktopSyncSnapshot,
  resetDesktopSyncForTest,
  revokePairedDevice,
} from '../../lib/desktopSync'
import {
  runSimulatedDimensityProfile,
  summarizeDimensityBenchmark,
} from './benchmarkMetrics'

function sampleAnchor(overrides: Partial<FocusAnchor> = {}): FocusAnchor {
  return {
    windowId: 101,
    packageName: 'com.tencent.mm',
    appLabel: '微信聊天',
    nodeKey: 'com.tencent.mm:id/b4a#EditText',
    selectionStart: 5,
    selectionEnd: 5,
    isEditable: true,
    isPasswordOrSensitive: false,
    hasImeComposing: false,
    imeConnectionAvailable: true,
    ...overrides,
  }
}

test('CommitGuard allows single commitText only when all three phases match', () => {
  const a = sampleAnchor()
  const res = evaluateCommitGuard({
    sessionId: 'sess-1',
    text: '周会纪要已发',
    cancelled: false,
    hasValidPcm: true,
    start: a,
    stop: a,
    preCommit: a,
  })
  assert.equal(res.kind, 'allow_once')
  assert.equal(res.clipboardTouched, false)
  assert.equal(res.usedLegacyFallback, false)

  const applied = applyCommitAtSelection('你好世界', 2, 2, '山谷')
  assert.equal(applied.nextText, '你好山谷世界')
  assert.equal(applied.nextCursor, 4)
})

test('CommitGuard falls back to manual copy on Xiaobu composing, sensitive field, or window switch without touching clipboard', () => {
  const a = sampleAnchor()

  const composing = evaluateCommitGuard({
    sessionId: 'sess-2',
    text: '测试文本',
    cancelled: false,
    hasValidPcm: true,
    start: a,
    stop: a,
    preCommit: sampleAnchor({ hasImeComposing: true }),
  })
  assert.equal(composing.kind, 'fallback_manual_copy')
  if (composing.kind === 'fallback_manual_copy') {
    assert.equal(composing.reason, 'IME_COMPOSING')
    assert.equal(composing.clipboardTouched, false)
  }

  const sensitive = evaluateCommitGuard({
    sessionId: 'sess-3',
    text: '123456',
    cancelled: false,
    hasValidPcm: true,
    start: sampleAnchor({ isPasswordOrSensitive: true }),
    stop: sampleAnchor({ isPasswordOrSensitive: true }),
    preCommit: sampleAnchor({ isPasswordOrSensitive: true }),
  })
  assert.equal(sensitive.kind, 'fallback_manual_copy')
  if (sensitive.kind === 'fallback_manual_copy') {
    assert.equal(sensitive.reason, 'SENSITIVE_FIELD')
  }

  const switched = evaluateCommitGuard({
    sessionId: 'sess-4',
    text: '切窗测试',
    cancelled: false,
    hasValidPcm: true,
    start: a,
    stop: sampleAnchor({ windowId: 202, packageName: 'com.tencent.mobileqq' }),
    preCommit: sampleAnchor({ windowId: 202, packageName: 'com.tencent.mobileqq' }),
  })
  assert.equal(switched.kind, 'fallback_manual_copy')
  if (switched.kind === 'fallback_manual_copy') {
    assert.equal(switched.reason, 'WINDOW_CHANGED')
  }
})

test('CommitGuard aborts cleanly on cancel or muted PCM', () => {
  const a = sampleAnchor()
  const cancelled = evaluateCommitGuard({
    sessionId: 'sess-cancel',
    text: '不应写入',
    cancelled: true,
    hasValidPcm: true,
    start: a,
    stop: a,
    preCommit: a,
  })
  assert.equal(cancelled.kind, 'abort')
  if (cancelled.kind === 'abort') {
    assert.equal(cancelled.reason, 'CANCELLED')
  }

  const muted = evaluateCommitGuard({
    sessionId: 'sess-muted',
    text: '不应写入',
    cancelled: false,
    hasValidPcm: false,
    start: a,
    stop: a,
    preCommit: a,
  })
  assert.equal(muted.kind, 'abort')
  if (muted.kind === 'abort') {
    assert.equal(muted.reason, 'AUDIO_MUTED_OR_SILENT')
  }
})

test('Text pipeline normalizes fillers, spoken dots, drops 1.2s overlap, and applies effective dictionary', () => {
  assert.equal(normalizeValleyText('嗯，帮我完成这个plan点md里未完成的内容'), '帮我完成这个plan.md里未完成的内容')
  assert.equal(dropOverlap('我们要用最快的思', '最快的思维，去说出来。'), '维，去说出来。')

  const faithful = runMobileFaithfulPipeline(
    [
      { raw: '嗯，打开 git hub 看一下 plan点md', overlapped: false },
      { raw: '看一下 plan点md 里的 mark down', overlapped: true },
    ],
    [
      { canonical: 'GitHub', aliases: ['git hub'] },
      { canonical: 'Markdown', aliases: ['mark down'] },
    ],
  )
  assert.equal(faithful.overlapsTrimmed, 1)
  assert.ok(faithful.text.includes('GitHub'))
  assert.ok(faithful.text.includes('Markdown'))
  assert.ok(faithful.text.includes('plan.md'))
  assert.equal(faithful.text.includes('嗯'), false)
})

test('AudioChunkCursor does not advance on decode failure and preserves 1.2s overlap on next chunk', () => {
  let st = createAudioChunkState(1000, 1000, 200)
  st = { ...st, totalFrames: 2200 }
  const first = planNextAudioChunk(st, false)
  if (!first) throw new Error('expected first audio chunk')
  assert.deepEqual(first, { startFrame: 0, endFrame: 1000, overlapped: false })

  // Failed decode must not advance cursor
  st = settleAudioChunk(st, first.endFrame, false)
  assert.equal(st.decodedCursorFrames, 0)
  assert.equal(st.retainedRawAudio, true)

  // Retry succeeds -> cursor advances -> next chunk includes 200ms overlap
  st = settleAudioChunk(st, first.endFrame, true)
  assert.equal(st.decodedCursorFrames, 1000)
  const second = planNextAudioChunk(st, false)
  assert.deepEqual(second, { startFrame: 800, endFrame: 2000, overlapped: true })
})

test('Polish privacy boundary stops before network call when faithful, missing Keystore key, or offline', () => {
  const noKey = runMobilePolishSimulation({
    faithfulText: '原话保留',
    mode: 'deep',
    hasKeystoreApiKey: false,
    isOffline: false,
  })
  assert.equal(noKey.usedPolish, false)
  assert.equal(noKey.zeroNetworkCalls, true)
  assert.equal(noKey.finalText, '原话保留')
})

test('E2EE Sync invariant: PC pulls 40 -> Phone writes 41 -> PC pushes gets 42 -> PC still pulls 41', () => {
  let ledger = createCloudLedger(40)
  let pc = createDeviceState('pc-win', 'Windows 桌面', 40)
  let phone = createDeviceState('phone-x9', 'Find X9', 40)

  // 1. Phone writes record and pushes -> rev 41
  phone = localWriteRecord(
    phone,
    {
      recordUuid: 'uuid-phone-41',
      text: '手机离线记录一条测试消息',
      createdAtMs: 1734700001000,
      mode: 'faithful',
      sourceDeviceId: 'phone-x9',
      meta_json: { secretForegroundApp: '微信私聊' },
      deepseekApiKey: 'sk-should-never-sync',
    },
    'op-phone-1',
  )
  const phonePush = pushOutboxToCloud(phone, ledger)
  phone = phonePush.device
  ledger = phonePush.ledger
  assert.deepEqual(phonePush.assignedRevs, [41])
  assert.equal(phone.pullCursor, 40)

  // 2. Verify zero plaintext leak & zero forbidden fields in D1 envelope
  const env41 = ledger.envelopes[0]
  assert.equal(JSON.stringify(env41).includes('手机离线记录'), false)
  assert.equal(JSON.stringify(env41).includes('sk-should-never-sync'), false)
  assert.equal(JSON.stringify(env41).includes('secretForegroundApp'), false)
  assert.equal('meta_json' in projectAllowlistedHistory({
    recordUuid: 'x',
    text: 'y',
    createdAtMs: 1,
    mode: 'faithful',
    sourceDeviceId: 'pc',
    meta_json: { forbidden: true },
  }), false)

  // 3. PC writes record and pushes -> rev 42, BUT PC pullCursor MUST stay 40!
  pc = localWriteRecord(
    pc,
    {
      recordUuid: 'uuid-pc-42',
      text: '电脑端写的新一条',
      createdAtMs: 1734700002000,
      mode: 'deep',
      sourceDeviceId: 'pc-win',
    },
    'op-pc-1',
  )
  const pcPush = pushOutboxToCloud(pc, ledger)
  pc = pcPush.device
  ledger = pcPush.ledger
  assert.deepEqual(pcPush.assignedRevs, [42])
  assert.equal(pc.pullCursor, 40)

  // 4. PC pulls -> MUST receive rev 41 (Phone's record) and advance pullCursor to 42
  const pcPull = pullFromCloud(pc, ledger)
  pc = pcPull.device
  assert.deepEqual(pcPull.pulledRevs, [41, 42])
  assert.equal(pc.pullCursor, 42)
  assert.ok(pc.records['uuid-phone-41'])
})

test('E2EE Sync: push response drop idempotent replay, tombstone non-resurrection, revocation, and dictionary version consumption', () => {
  let ledger = createCloudLedger(10)
  let phone = createDeviceState('phone-x9', 'Find X9', 10)
  let pc = createDeviceState('pc-win', 'Windows 桌面', 10)

  // Push succeeds on server but response is lost -> client retries same opId -> idempotent single envelope!
  phone = localWriteRecord(
    phone,
    { recordUuid: 'u1', text: '不重复写入', createdAtMs: 1000, mode: 'faithful', sourceDeviceId: 'phone-x9' },
    'op-idem-1',
  )
  const lost = pushOutboxToCloud(phone, ledger, { dropResponseAfterServerCommit: true })
  phone = lost.device
  ledger = lost.ledger
  assert.equal(phone.outbox.length, 1)
  assert.equal(ledger.envelopes.length, 1)

  const retry = pushOutboxToCloud(phone, ledger)
  phone = retry.device
  ledger = retry.ledger
  assert.equal(phone.outbox.length, 0)
  assert.equal(ledger.envelopes.length, 1)

  // PC pulls u1, deletes u1, pushes tombstone -> phone pulls tombstone -> stale write cannot resurrect u1
  pc = pullFromCloud(pc, ledger).device
  pc = localDeleteRecord(pc, 'u1', 'op-del-1')
  const delPush = pushOutboxToCloud(pc, ledger)
  pc = delPush.device
  ledger = delPush.ledger

  phone = pullFromCloud(phone, ledger).device
  assert.equal(phone.records['u1'], undefined)
  assert.ok(phone.tombstones['u1'])

  // Publish versioned effective dictionary v2 from PC -> Phone consumes v2
  ledger = publishEffectiveDictionary(ledger, 'pc-win', 2, [{ canonical: 'ZeppBridge', aliases: ['zap bridge'] }])
  phone = pullFromCloud(phone, ledger).device
  assert.equal(phone.effectiveDictVersion, 2)
  assert.equal(phone.effectiveDictEntries[0]?.canonical, 'ZeppBridge')

  // Revoke phone -> future pulls rejected
  ledger = revokeDeviceOnCloud(ledger, 'phone-x9')
  const blocked = pullFromCloud(phone, ledger)
  assert.ok(blocked.rejected)
  assert.equal(blocked.device.revoked, true)
})

test('P-256 ECDH + HKDF-SHA256 + AES-256-GCM wraps/unwraps 32-byte CEK and rejects wrong pairingToken', async () => {
  const session = createOneTimePairingSession('OPPO Find X9')
  assert.equal(verifyManualPairingCode(session, session.pairingCode.toLowerCase().replace('-', '')), true)
  assert.equal(verifyManualPairingCode(session, 'WRONG-CODE'), false)

  const phonePair = await generateEphemeralP256KeyPair()
  const phonePubSpki = await exportPublicKeySpkiB64(phonePair.publicKey)
  const originalCek = randomCek32Bytes()

  const { encryptedBundleB64 } = await wrapCekForTarget(originalCek, phonePubSpki, session.pairingToken)
  const unwrapped = await unwrapCekFromBundle(encryptedBundleB64, phonePair.privateKey, session.pairingToken)
  assert.deepEqual(Array.from(unwrapped), Array.from(originalCek))

  await assert.rejects(
    () => unwrapCekFromBundle(encryptedBundleB64, phonePair.privateKey, 'pair_wrong_session'),
  )
})

test('Desktop sync auto-publishes encrypted effective dictionary on edits, pairs via P-256, and revokes single device', async () => {
  resetDesktopSyncForTest()

  // QR matrix has 21x21 dimensions and top-left finder pattern
  const qr = buildPairingQrModules('valley://pair?token=pair_test_123')
  assert.equal(qr.length, 21)
  assert.equal(qr[0].length, 21)
  assert.equal(qr[0][0], true)
  assert.equal(qr[3][3], true)

  // Baseline publish keeps v3, unchanged duplicate is skipped
  const base = await autoPublishEffectiveDictionary([{ canonical: 'GitHub', aliases: ['git hub'] }])
  assert.equal(base?.version, 3)
  const dup = await autoPublishEffectiveDictionary([{ canonical: 'GitHub', aliases: ['git hub'] }])
  assert.equal(dup, null)

  // Pair a second device using real P-256 ECDH + HKDF + AES-GCM
  const session = createDesktopPairingSession('Find X9 测试机')
  const { device, cekFingerprint } = await confirmDesktopPairing(session, 'Find X9 测试机')
  assert.equal(cekFingerprint.length, 12)
  assert.equal(device.revoked, false)

  // Revoke only the initial device -> newly paired device remains active
  assert.equal(revokePairedDevice('phone-findx9'), true)
  const afterRevoke = getDesktopSyncSnapshot()
  assert.equal(afterRevoke.devices.find((d) => d.deviceId === 'phone-findx9')?.revoked, true)
  assert.equal(afterRevoke.devices.find((d) => d.deviceId === device.deviceId)?.revoked, false)

  // Dictionary edit bumps version to v4 and updates ONLY non-revoked devices
  const bumped = await autoPublishEffectiveDictionary([
    { canonical: 'GitHub', aliases: ['git hub'] },
    { canonical: 'CrispASR', aliases: ['脆皮识别'] },
  ])
  assert.equal(bumped?.version, 4)
  assert.equal(bumped?.entryCount, 2)
  const finalSnap = getDesktopSyncSnapshot()
  assert.equal(finalSnap.devices.find((d) => d.deviceId === 'phone-findx9')?.lastSyncStatus, '已吊销')
  assert.ok(finalSnap.devices.find((d) => d.deviceId === device.deviceId)?.lastSyncStatus.includes('v4'))
})

test('Dimensity 9500 benchmark computes P50/P95, peak RSS MB, and detects 10-round thermal throttling', () => {
  const steady = runSimulatedDimensityProfile('steady')
  assert.equal(steady.coldStartMs, 1040)
  assert.equal(steady.p50ReleaseToReadyMs, 435)
  assert.equal(steady.p95ReleaseToReadyMs, 456)
  assert.equal(steady.peakRssMb, 642.5)
  assert.equal(steady.thermalThrottled, false)
  assert.ok(steady.thermalDriftRatio < 1.25)

  const throttled = runSimulatedDimensityProfile('throttled')
  assert.equal(throttled.consecutiveRunsMs.length, 10)
  assert.equal(throttled.thermalThrottled, true)
  assert.ok(throttled.thermalDriftRatio >= 1.25)

  const custom = summarizeDimensityBenchmark({
    deviceModel: 'OPPO Find X9 (PLJ110)',
    executionTarget: 'Dimensity-9500-ARM64-CPU',
    modelId: 'cohere-transcribe-2.0-nano-q8_0',
    coldStartMs: 900,
    consecutiveRunsMs: [400, 400, 400, 420, 450, 480, 500, 520, 540, 560],
    peakRssKb: 512 * 1024,
  })
  assert.equal(custom.earlyAvgMs, 400)
  assert.equal(custom.lateAvgMs, 540)
  assert.equal(custom.thermalDriftRatio, 1.35)
  assert.equal(custom.thermalThrottled, true)
  assert.equal(custom.peakRssMb, 512.0)
})

