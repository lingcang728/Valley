import { useMemo, useState } from 'react'
import { GlassInput } from '@/components/liquid-glass/glass-input'
import { toast } from '@/components/liquid-glass/glass-toast'
import {
  buildPairingQrModules,
  confirmDesktopPairing,
  createDesktopPairingSession,
  revokePairedDevice,
  setDesktopWorkerUrl,
  useDesktopSync,
} from '@/lib/desktopSync'
import type { OneTimePairingSession } from '@/mobile/engine/syncContract'
import { Card, CardButton, Empty, Row } from './ui'

export function SyncDevicesCard() {
  const sync = useDesktopSync()
  const [pairing, setPairing] = useState<OneTimePairingSession | null>(null)
  const [targetName, setTargetName] = useState('OPPO Find X9')
  const [confirming, setConfirming] = useState(false)

  const qrPayload = useMemo(() => {
    if (!pairing) return ''
    const base = sync.workerUrl ? `&server=${encodeURIComponent(sync.workerUrl)}` : ''
    return `valley://pair?token=${encodeURIComponent(pairing.pairingToken)}${base}`
  }, [pairing, sync.workerUrl])

  const qrModules = useMemo(() => (qrPayload ? buildPairingQrModules(qrPayload) : []), [qrPayload])

  const openPairing = () => {
    setPairing(createDesktopPairingSession(targetName || 'OPPO Find X9'))
  }

  const handleConfirmPairing = async () => {
    if (!pairing || confirming) return
    setConfirming(true)
    try {
      const { device } = await confirmDesktopPairing(pairing, targetName)
      setPairing(null)
      toast(`已配对 ${device.deviceName}`)
    } catch {
      toast('配对密钥交换失败')
    } finally {
      setConfirming(false)
    }
  }

  const handleRevoke = (deviceId: string, deviceName: string) => {
    if (revokePairedDevice(deviceId)) {
      toast(`已吊销 ${deviceName}`)
    }
  }

  return (
    <Card
      title="跨端同步"
      aside={
        <CardButton size="sm" onClick={() => (pairing ? setPairing(null) : openPairing())}>
          {pairing ? '收起' : '配对新设备'}
        </CardButton>
      }
    >
      <Row label="有效词表">
        <span className="text-body text-ink-2 tabular-nums">
          v{sync.publishedDict.version}
          {sync.publishedDict.entryCount > 0 ? ` · ${sync.publishedDict.entryCount} 条` : ''}
        </span>
      </Row>

      <Row label="同步服务">
        <GlassInput
          className="glass-fallback w-64 max-w-full"
          inputClassName="text-body"
          size="sm"
          clearLabel="清空"
          aria-label="同步服务地址"
          placeholder="https://sync.example.workers.dev"
          value={sync.workerUrl}
          onValueChange={setDesktopWorkerUrl}
        />
      </Row>

      {pairing && (
        <div className="well mt-3 flex flex-col gap-4 p-4 sm:flex-row sm:items-center">
          <div className="flex size-[116px] shrink-0 items-center justify-center rounded-[14px] bg-white p-2 shadow-sm">
            <svg
              viewBox="0 0 21 21"
              className="size-full"
              role="img"
              aria-label="配对二维码"
              shapeRendering="crispEdges"
            >
              <rect width="21" height="21" fill="#ffffff" />
              {qrModules.map((row, r) =>
                row.map((on, c) =>
                  on ? <rect key={`${r}-${c}`} x={c} y={r} width="1" height="1" fill="#161d19" /> : null,
                ),
              )}
            </svg>
          </div>

          <div className="min-w-0 flex-1 space-y-2.5">
            <div className="flex items-center justify-between gap-3">
              <span className="font-mono text-[18px] font-semibold tracking-wider text-ink select-text">
                {pairing.pairingCode}
              </span>
              <span className="text-body text-muted tabular-nums">{pairing.expiresInSeconds}s</span>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <GlassInput
                className="glass-fallback min-w-40 flex-1 w-auto !shrink"
                inputClassName="text-body"
                size="sm"
                clearLabel="清空"
                aria-label="新设备名称"
                placeholder="设备名称"
                value={targetName}
                onValueChange={setTargetName}
              />
              <CardButton size="sm" disabled={confirming} onClick={() => void handleConfirmPairing()}>
                {confirming ? '封装中…' : '确认配对'}
              </CardButton>
              <CardButton size="sm" onClick={openPairing}>
                重新生成
              </CardButton>
            </div>
          </div>
        </div>
      )}

      <div className="mt-4">
        <div className="mb-2 text-label font-medium text-ink">已配对设备</div>
        {sync.devices.length === 0 ? (
          <Empty>暂无已配对设备</Empty>
        ) : (
          <ul className="list divide-y divide-line">
            {sync.devices.map((dev) => (
              <li
                key={dev.deviceId}
                className="flex flex-wrap items-center justify-between gap-3 px-4 py-3"
              >
                <div className="flex min-w-0 flex-wrap items-center gap-x-4 gap-y-1">
                  <span className="text-label font-semibold text-ink">{dev.deviceName}</span>
                  <span className="text-body text-muted tabular-nums">{dev.pairedAtLabel}</span>
                  <span
                    className={`text-body ${
                      dev.revoked ? 'text-danger' : 'text-brand-strong'
                    }`}
                  >
                    {dev.lastSyncStatus}
                  </span>
                </div>
                {!dev.revoked && (
                  <CardButton
                    size="sm"
                    onClick={() => handleRevoke(dev.deviceId, dev.deviceName)}
                  >
                    吊销
                  </CardButton>
                )}
              </li>
            ))}
          </ul>
        )}
      </div>
    </Card>
  )
}
