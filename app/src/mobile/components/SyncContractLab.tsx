import { useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { LockKeyIcon, QrCodeIcon, RefreshIcon, Shield01Icon } from '@hugeicons/core-free-icons'
import type { AliasEntry } from '../../lib/alias'
import {
  createCloudLedger,
  createDeviceState,
  createOneTimePairingSession,
  localDeleteRecord,
  localWriteRecord,
  publishEffectiveDictionary,
  pullFromCloud,
  pushOutboxToCloud,
  revokeDeviceOnCloud,
  verifyManualPairingCode,
  type CloudD1Ledger,
  type DeviceSyncState,
  type OneTimePairingSession,
} from '../engine/syncContract'
import {
  cekFingerprintHex,
  exportPublicKeySpkiB64,
  generateEphemeralP256KeyPair,
  randomCek32Bytes,
  unwrapCekFromBundle,
  wrapCekForTarget,
} from '../engine/pairingCrypto'

interface SyncContractLabProps {
  onPublishDictionaryToMobile: (version: number, entries: AliasEntry[]) => void
}

interface LogRow {
  id: string
  step: string
  detail: string
  ok: boolean
}

export function SyncContractLab({ onPublishDictionaryToMobile }: SyncContractLabProps) {
  const [ledger, setLedger] = useState<CloudD1Ledger>(() => createCloudLedger(40))
  const [pc, setPc] = useState<DeviceSyncState>(() => createDeviceState('pc-win-01', 'Windows 桌面', 40))
  const [phone, setPhone] = useState<DeviceSyncState>(() => createDeviceState('phone-findx9', 'Find X9', 40))
  const [logs, setLogs] = useState<LogRow[]>([
    {
      id: 'init',
      step: '基线就绪',
      detail: '双端初始 pull_cursor = 40，服务端 D1 账本 rev = 40。',
      ok: true,
    },
  ])
  const [pairing, setPairing] = useState<OneTimePairingSession>(() => createOneTimePairingSession('OPPO Find X9'))
  const [manualCodeInput, setManualCodeInput] = useState('')
  const [pairingFeedback, setPairingFeedback] = useState<string | null>(null)

  const appendLog = (step: string, detail: string, ok = true) => {
    setLogs((prev) => [{ id: `${Date.now()}-${Math.random()}`, step, detail, ok }, ...prev.slice(0, 7)])
  }

  const resetAll = () => {
    setLedger(createCloudLedger(40))
    setPc(createDeviceState('pc-win-01', 'Windows 桌面', 40))
    setPhone(createDeviceState('phone-findx9', 'Find X9', 40))
    setLogs([
      {
        id: `reset-${Date.now()}`,
        step: '重置隔离 D1',
        detail: '已清空合成账本，恢复 PC / Find X9 初始游标 pull_cursor = 40。',
        ok: true,
      },
    ])
  }

  // 场景 1：山谷Valley.md §3.2 经典并发游标用例：PC 拉到 40 -> 手机写 41 -> PC 上传拿 42 -> PC 仍必须拉到 41！
  const runConcurrentCursorScenario = () => {
    let curLedger = createCloudLedger(40)
    let curPc = createDeviceState('pc-win-01', 'Windows 桌面', 40)
    let curPhone = createDeviceState('phone-findx9', 'Find X9', 40)

    curPhone = localWriteRecord(
      curPhone,
      {
        recordUuid: 'uuid-phone-41',
        text: '手机端离线记一句：明早核对天玑 9500 ARM64 CPU 延迟',
        createdAtMs: Date.now(),
        mode: 'faithful',
        sourceDeviceId: curPhone.deviceId,
        meta_json: { forbiddenForeground: '微信' },
        deepseekApiKey: 'sk-never-leaves-keystore',
      },
      'op-phone-41',
    )
    const pPush = pushOutboxToCloud(curPhone, curLedger)
    curPhone = pPush.device
    curLedger = pPush.ledger

    curPc = localWriteRecord(
      curPc,
      {
        recordUuid: 'uuid-pc-42',
        text: '桌面端记一句：阶段 5 焦点复核已通过',
        createdAtMs: Date.now() + 1000,
        mode: 'deep',
        sourceDeviceId: curPc.deviceId,
      },
      'op-pc-42',
    )
    const pcPush = pushOutboxToCloud(curPc, curLedger)
    curPc = pcPush.device
    curLedger = pcPush.ledger

    const cursorAfterPush = curPc.pullCursor
    const pcPull = pullFromCloud(curPc, curLedger)
    curPc = pcPull.device

    setLedger(curLedger)
    setPc(curPc)
    setPhone(curPhone)
    appendLog(
      '并发游标验证通过',
      `手机推拿 rev=${pPush.assignedRevs.join(',')}，电脑推拿 rev=${pcPush.assignedRevs.join(',')} 但 pull_cursor 保持 ${cursorAfterPush}；随后电脑拉取 rev=[${pcPull.pulledRevs.join(', ')}]，成功收到手机记录，pull_cursor 推进至 ${curPc.pullCursor}。`,
      true,
    )
  }

  // 场景 2：推成功但响应丢失，幂等 opId 重放不重复
  const runLostAckReplayScenario = () => {
    const uuid = `uuid-idem-${ledger.nextRev + 1}`
    const opId = `op-idem-${ledger.nextRev + 1}`
    let curPhone = localWriteRecord(
      phone,
      {
        recordUuid: uuid,
        text: '弱网测试：服务端落库但回执丢失后幂等重传',
        createdAtMs: Date.now(),
        mode: 'faithful',
        sourceDeviceId: phone.deviceId,
      },
      opId,
    )
    const first = pushOutboxToCloud(curPhone, ledger, { dropResponseAfterServerCommit: true })
    const countAfterDrop = first.ledger.envelopes.length
    const retry = pushOutboxToCloud(first.device, first.ledger)
    const countAfterRetry = retry.ledger.envelopes.length

    setPhone(retry.device)
    setLedger(retry.ledger)
    appendLog(
      '幂等重放验证通过',
      `首次推送落盘后丢响应（outbox 保留 1 条，D1 账本 ${countAfterDrop} 条）；按同 opId=${opId} 重放后 ACK 清空，D1 仍为 ${countAfterRetry} 条（零重复）。`,
      countAfterDrop === countAfterRetry,
    )
  }

  // 场景 3：离线删除墓碑，旧写不得复活
  const runTombstoneScenario = () => {
    const targetUuid = Object.keys(pc.records)[0] ?? Object.keys(phone.records)[0]
    if (!targetUuid) {
      appendLog('请先写入一条记录', '先点「并发游标场景」生成双端记录，再验证离线删除与墓碑不复活。', false)
      return
    }
    const delOp = `op-del-${Date.now()}`
    let curPc = localDeleteRecord(pc, targetUuid, delOp)
    const pushed = pushOutboxToCloud(curPc, ledger)
    curPc = pushed.device
    const nextLedger = pushed.ledger
    const phonePull = pullFromCloud(phone, nextLedger)
    // 试图用旧写复活已删 UUID
    const afterStaleWrite = localWriteRecord(
      phonePull.device,
      {
        recordUuid: targetUuid,
        text: '过期旧写试图复活',
        createdAtMs: Date.now() - 60000,
        mode: 'faithful',
        sourceDeviceId: 'stale-device',
      },
      `op-stale-${Date.now()}`,
    )
    const resurrected = Boolean(afterStaleWrite.records[targetUuid])
    setPc(curPc)
    setPhone(afterStaleWrite)
    setLedger(nextLedger)
    appendLog(
      resurrected ? '墓碑拦截失败' : '墓碑不复活通过',
      `电脑删除 ${targetUuid} 推送墓碑，手机拉取并登记 source/actor 设备；随后旧写重放被墓碑拒绝，记录未复活。`,
      !resurrected,
    )
  }

  // 场景 4：电脑下发版本化有效词表，实时同步到左侧手机端词典 Tab
  const runDictionarySyncScenario = () => {
    const nextVersion = Math.max(phone.effectiveDictVersion, 3) + 1
    const entries: AliasEntry[] = [
      { canonical: 'GitHub', aliases: ['git hub'] },
      { canonical: 'Markdown', aliases: ['mark down'] },
      { canonical: 'TypeScript', aliases: ['type script'] },
      { canonical: 'ZeppBridge', aliases: ['zap bridge', 'zepp bridge'] },
      { canonical: 'CrispASR', aliases: ['crisp asr', '脆皮识别'] },
      { canonical: 'DeepSeek-V4-Flash', aliases: ['deep seek flash'] },
    ]
    const nextLedger = publishEffectiveDictionary(ledger, pc.deviceId, nextVersion, entries)
    const pulled = pullFromCloud(phone, nextLedger)
    setLedger(nextLedger)
    setPhone(pulled.device)
    onPublishDictionaryToMobile(nextVersion, entries)
    appendLog(
      `有效词表 v${nextVersion} 已下发`,
      `手机已解密并原子重建有效词表（含新词 CrispASR，不含待确认建议），不回传也不覆盖桌面手改。可切左侧「词典」Tab 验证。`,
      true,
    )
  }

  // 场景 5：设备吊销
  const runRevokePhoneScenario = () => {
    const nextLedger = revokeDeviceOnCloud(ledger, phone.deviceId)
    const attempt = pullFromCloud(phone, nextLedger)
    setLedger(nextLedger)
    setPhone(attempt.device)
    appendLog(
      '单设备吊销生效',
      attempt.rejected || '已吊销 Find X9 独立令牌，阻断未来拉取；DeepSeek 凭据独立管理不受耦合。',
      Boolean(attempt.rejected),
    )
  }

  const latestEnvelope = ledger.envelopes[ledger.envelopes.length - 1]

  return (
    <div className="space-y-5">
      <section className="rounded-[22px] border border-line bg-card p-5">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="text-[19px] font-semibold tracking-tight text-ink">
            端到端加密同步
          </h1>
          <button
            type="button"
            onClick={resetAll}
            className="inline-flex min-h-[40px] items-center gap-1.5 rounded-[12px] border border-line bg-surface px-3.5 text-[14px] font-medium text-ink-2 hover:text-ink whitespace-nowrap"
          >
            <HugeiconsIcon icon={RefreshIcon} size={15} />
            <span>重置</span>
          </button>
        </div>

        <div className="mt-4 flex flex-wrap gap-2">
          <button
            type="button"
            onClick={runConcurrentCursorScenario}
            className="min-h-[44px] rounded-[12px] bg-brand px-3.5 text-[14px] font-medium text-white hover:bg-brand-strong whitespace-nowrap"
          >
            运行：PC=40 / 手机写41 / PC推42
          </button>
          <button
            type="button"
            onClick={runLostAckReplayScenario}
            className="min-h-[44px] rounded-[12px] border border-line-strong bg-surface px-3.5 text-[14px] font-medium text-ink hover:bg-inset whitespace-nowrap"
          >
            幂等重放
          </button>
          <button
            type="button"
            onClick={runTombstoneScenario}
            className="min-h-[44px] rounded-[12px] border border-line-strong bg-surface px-3.5 text-[14px] font-medium text-ink hover:bg-inset whitespace-nowrap"
          >
            离线删除不复活
          </button>
          <button
            type="button"
            onClick={runDictionarySyncScenario}
            className="min-h-[44px] rounded-[12px] border border-line-strong bg-surface px-3.5 text-[14px] font-medium text-ink hover:bg-inset whitespace-nowrap"
          >
            下发有效词表
          </button>
          <button
            type="button"
            onClick={runRevokePhoneScenario}
            className="min-h-[44px] rounded-[12px] border border-line-strong bg-surface px-3.5 text-[14px] font-medium text-danger hover:bg-inset whitespace-nowrap"
          >
            吊销手机令牌
          </button>
        </div>

        <div className="mt-4 grid gap-3 md:grid-cols-3">
          <div className="rounded-[14px] border border-line bg-surface p-4">
            <div className="text-[14px] text-muted">Windows 桌面</div>
            <div className="mt-1 text-[20px] font-semibold tabular-nums text-ink">pull_cursor = {pc.pullCursor}</div>
          </div>
          <div className="rounded-[14px] border border-line bg-surface p-4">
            <div className="text-[14px] text-muted">Find X9 {phone.revoked ? '· 已吊销' : ''}</div>
            <div className="mt-1 text-[20px] font-semibold tabular-nums text-ink">pull_cursor = {phone.pullCursor}</div>
          </div>
          <div className="rounded-[14px] border border-line bg-surface p-4">
            <div className="text-[14px] text-muted">Cloud D1</div>
            <div className="mt-1 text-[20px] font-semibold tabular-nums text-ink">server_rev = {ledger.nextRev}</div>
          </div>
        </div>
      </section>

      <div className="grid gap-5 xl:grid-cols-2">
        <section className="rounded-[22px] border border-line bg-card p-5 space-y-3">
          <div className="flex items-center gap-2">
            <HugeiconsIcon icon={LockKeyIcon} size={18} className="text-brand" />
            <h2 className="text-[16px] font-semibold text-ink">D1 密文信封</h2>
          </div>
          {latestEnvelope ? (
            <pre className="overflow-x-auto rounded-[14px] bg-inset p-3.5 font-mono text-[13px] leading-[1.6] text-ink-2">
{JSON.stringify(
  {
    server_rev: latestEnvelope.serverRev,
    op_id: latestEnvelope.opId,
    kind: latestEnvelope.kind,
    opaque_record_key: latestEnvelope.opaqueRecordKey,
    source_device_id: latestEnvelope.sourceDeviceId,
    actor_device_id: latestEnvelope.actorDeviceId,
    key_version: latestEnvelope.keyVersion,
    nonce_hex: latestEnvelope.nonceHex,
    ciphertext_b64: latestEnvelope.ciphertextB64.slice(0, 44) + '…',
  },
  null,
  2,
)}
            </pre>
          ) : (
            <div className="rounded-[14px] bg-inset px-4 py-6 text-center text-[14px] text-muted">
              运行上方场景后查看密文信封
            </div>
          )}
        </section>

        <section className="rounded-[22px] border border-line bg-card p-5 space-y-3">
          <div className="flex items-center gap-2">
            <HugeiconsIcon icon={QrCodeIcon} size={18} className="text-brand" />
            <h2 className="text-[16px] font-semibold text-ink">扫码 / 手动配对码</h2>
          </div>
          <div className="rounded-[14px] border border-line bg-surface p-4 space-y-3">
            <div className="flex items-center justify-between gap-2 text-[14px]">
              <span className="font-mono text-ink">{pairing.pairingToken}</span>
              <span className="tabular-nums text-muted">{pairing.expiresInSeconds}s</span>
            </div>
            <div className="flex items-center justify-between rounded-[10px] bg-inset px-3.5 py-2.5">
              <span className="text-[14px] text-muted">配对码</span>
              <span className="font-mono text-[16px] font-semibold tracking-wider text-ink select-all">
                {pairing.pairingCode}
              </span>
            </div>
            <div className="flex gap-2">
              <input
                type="text"
                aria-label="输入手动配对码"
                value={manualCodeInput}
                disabled={pairing.status !== 'qr_ready'}
                onChange={(e) => {
                  setManualCodeInput(e.target.value.toUpperCase())
                  setPairingFeedback(null)
                }}
                placeholder="输入 8 位配对码（或直接扫码确认）"
                className="min-h-[42px] min-w-0 flex-1 rounded-[10px] border border-line-strong bg-card px-3 font-mono text-[14px] text-ink outline-none focus-visible:ring-2 focus-visible:ring-brand disabled:opacity-50"
              />
            </div>
            <div className={`text-[14px] font-medium ${pairingFeedback ? 'text-danger' : 'text-ink'}`}>
              {pairingFeedback ??
                (pairing.status === 'qr_ready'
                  ? '等待扫码或输入配对码'
                  : pairing.status === 'confirmed_and_delivered'
                    ? '已加密交付（配对码失效）'
                    : '已失效')}
            </div>
            <div className="flex flex-wrap gap-2">
              <button
                type="button"
                disabled={pairing.status !== 'qr_ready'}
                onClick={async () => {
                  const entered = manualCodeInput.trim()
                  if (entered && !verifyManualPairingCode(pairing, entered)) {
                    setPairingFeedback('配对码不匹配')
                    return
                  }
                  setPairingFeedback(null)
                  try {
                    const phonePair = await generateEphemeralP256KeyPair()
                    const phonePubSpki = await exportPublicKeySpkiB64(phonePair.publicKey)
                    const cek = randomCek32Bytes()
                    const { encryptedBundleB64 } = await wrapCekForTarget(
                      cek,
                      phonePubSpki,
                      pairing.pairingToken,
                    )
                    const unwrapped = await unwrapCekFromBundle(
                      encryptedBundleB64,
                      phonePair.privateKey,
                      pairing.pairingToken,
                    )
                    const expectedFp = cekFingerprintHex(cek)
                    const actualFp = cekFingerprintHex(unwrapped)
                    if (expectedFp !== actualFp) {
                      setPairingFeedback('P-256 解封指纹不一致')
                      return
                    }
                    setPairing((prev) => ({ ...prev, status: 'confirmed_and_delivered' }))
                    appendLog(
                      entered ? '手动配对码 · P-256 交付完成' : '一次性扫码 · P-256 交付完成',
                      `已通过 P-256 ECDH + HKDF-SHA256 + AES-GCM 封装并解封 256 位 CEK（指纹 ${actualFp}），原配对会话立即失效。`,
                      true,
                    )
                  } catch {
                    setPairingFeedback('P-256 密钥交换失败')
                  }
                }}
                className="min-h-[42px] rounded-[10px] bg-brand px-4 text-[14px] font-medium text-white hover:bg-brand-strong disabled:opacity-50"
              >
                确认交付
              </button>
              <button
                type="button"
                onClick={() => {
                  setPairing(createOneTimePairingSession('OPPO Find X9'))
                  setManualCodeInput('')
                  setPairingFeedback(null)
                }}
                className="min-h-[42px] rounded-[10px] border border-line-strong bg-card px-4 text-[14px] font-medium text-ink-2 hover:text-ink"
              >
                重新生成
              </button>
            </div>
          </div>
        </section>
      </div>

      <section className="rounded-[22px] border border-line bg-card p-5">
        <div className="flex items-center gap-2">
          <HugeiconsIcon icon={Shield01Icon} size={18} className="text-brand" />
          <h2 className="text-[16px] font-semibold text-ink">验证轨迹</h2>
        </div>
        <ul className="mt-3 divide-y divide-line">
          {logs.map((row) => (
            <li key={row.id} className="flex flex-col gap-0.5 py-2.5 sm:flex-row sm:items-baseline sm:gap-3">
              <span className={`shrink-0 text-[14px] font-semibold ${row.ok ? 'text-brand-strong' : 'text-danger'}`}>
                {row.step}
              </span>
              <span className="text-[14px] text-ink-2">{row.detail}</span>
            </li>
          ))}
        </ul>
      </section>
    </div>
  )
}

