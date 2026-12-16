import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { CapsuleView, type CapsuleState } from '@/capsule/CapsuleView'
import { isTauri, useConfig } from '@/lib/config'
import { Card, CardSwitch, CardTabs, Row } from './ui'

interface AppInfo {
  version: string
  rev: string
  diag: boolean
}

type Preview = 'recording' | 'processing' | 'nothing' | 'toast' | 'error'

const STATES = [
  { value: 'recording', label: '录音' },
  { value: 'processing', label: '处理中' },
  { value: 'nothing', label: '没听到' },
  { value: 'toast', label: '无输入框' },
  { value: 'error', label: '写不进去' },
] as const

const VIEW: Record<Preview, { state: CapsuleState; text: string; note: string }> = {
  recording: { state: 'listening', text: '', note: '' },
  processing: { state: 'working', text: '', note: '整理中' },
  nothing: { state: 'error', text: '没有听到说话', note: '' },
  toast: { state: 'toast', text: '没有输入框，已复制 · Ctrl+V 粘贴', note: '' },
  error: { state: 'error', text: '写不进去，点右边复制', note: '' },
}

/** 假桌面：胶囊浮在一张风景色上，好看清玻璃在别的窗口上的样子（全站唯一允许的裸色值）。 */
const DESK = 'bg-[#a9c4b6] bg-[linear-gradient(155deg,#6f8f80_0%,#a9c4b6_45%,#e9dcc2_100%)]'

/** 设置页只有「胶囊」与「关于」两张卡：直接等高并排居中呈现，不再硬塞进 3D 卡叠。 */
export function SettingsPage() {
  return (
    <div className="settings-stage">
      <div className="settings-grid">
        <article className="settings-card">
          <CapsulePreview />
        </article>
        <article className="settings-card">
          <AboutCard />
        </article>
      </div>
    </div>
  )
}

/** 胶囊各状态的样子。背景是一块假桌面，好看清玻璃在别的窗口上的效果。 */
function CapsulePreview() {
  const [state, setState] = useState<Preview>('recording')
  const v = VIEW[state]
  return (
    <Card title="胶囊">
      <CardTabs aria-label="胶囊状态" options={STATES} value={state} onValueChange={(x) => setState(x as Preview)} />
      <div data-theme="light" className={`relative mt-4 min-h-[300px] flex-1 overflow-hidden rounded-[18px] ${DESK}`}>
        <div className="absolute top-7 left-7 w-[56%] rounded-2xl bg-white/95 p-5 text-body text-neutral-700 shadow-xl">
          <div className="mb-3 flex gap-1.5">
            <span className="size-2.5 rounded-full bg-rose-300" />
            <span className="size-2.5 rounded-full bg-amber-300" />
            <span className="size-2.5 rounded-full bg-emerald-300" />
          </div>
          <p className="font-medium text-neutral-900">给 CI 的说明</p>
          <p className="mt-1 text-neutral-500">{state === 'error' ? '焦点已经切走' : '|'}</p>
        </div>
        <div className="absolute top-16 right-7 w-48 rounded-2xl bg-neutral-900/85 p-4 font-mono text-[13px] leading-6 text-neutral-100 shadow-xl">
          $ gh run list
          <br />✓ build · main
          <br />✓ test · main
          <br />● deploy · queued
        </div>
        <div className="absolute inset-x-0 bottom-7 flex justify-center">
          <CapsuleView state={v.state} text={v.text} note={v.note} />
        </div>
      </div>
    </Card>
  )
}

function AboutCard() {
  const [cfg, patch] = useConfig()
  const [info, setInfo] = useState<AppInfo | null>(null)
  useEffect(() => {
    if (!isTauri()) return
    void invoke<AppInfo>('get_app_info').then(setInfo).catch(() => {})
  }, [])
  const audioValue = info?.diag ? '仅留最近一条（诊断中）' : '识别完就丢'
  const audioHelp = info?.diag
    ? '普通模式下识别完即丢弃原音，历史库不存音频。当前日志目录存在 `diag.on`，会覆盖保留最近一条原音（`diag-last.wav`，超过 3 分钟不留）；删掉该文件即恢复不留原音。'
    : '历史库只存文字与诊断统计，不存音频。仅在日志目录手动放置 `diag.on` 时，才会覆盖保留最近一条原音用于排障。'
  return (
    <Card title="关于">
      <Row label="版本">
        <span className="text-body text-ink-2 tabular-nums">
          {info ? `${info.version} (${info.rev})` : '—'}
        </span>
      </Row>
      <Row label="开机自启动" help="登录 Windows 后山谷自动在托盘里启动，不弹窗口。">
        <CardSwitch checked={cfg.autostart} onChange={v => void patch({ autostart: v })} />
      </Row>
      <Row label="识别模型" help="Cohere Transcribe 2 混合量化，常驻显卡约 1.7 GB。">
        <span className="text-body text-ink-2">Cohere Transcribe 2</span>
      </Row>
      <Row label="整理" help="「整理」模式调用你配的文本 API（默认 DeepSeek），只发文字。">
        <span className="text-body text-ink-2">云端文本 API</span>
      </Row>
      <Row label="录音" help={audioHelp}>
        <span className="text-body text-ink-2">{audioValue}</span>
      </Row>
      <Row label="设置和词典" help="存在 `%APPDATA%\local.valley.voice`，**不上传**。">
        <span className="text-body text-ink-2">只在本机</span>
      </Row>
      <Row label="联网">
        <span className="text-body text-ink-2">只在整理模式</span>
      </Row>
    </Card>
  )
}
