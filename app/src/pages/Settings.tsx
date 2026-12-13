import { useEffect, useState } from 'react'
import { version } from '../../src-tauri/tauri.conf.json'
import { CapsuleView, type CapsuleState } from '@/capsule/CapsuleView'
import { Card, CardButton, CardTabs, Row, usePageActive } from './ui'
import { ModelsCard } from './ModelsCard'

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
  processing: { state: 'working', text: '', note: '自然整理中' },
  nothing: { state: 'error', text: '没有听到说话', note: '' },
  toast: { state: 'card', text: '请帮我整理这段文字。', note: '未确认原输入框' },
  error: { state: 'error', text: '写不进去，点右边复制', note: '' },
}

/** 假桌面：胶囊浮在一张风景色上，好看清玻璃在别的窗口上的样子（全站唯一允许的裸色值）。 */
const DESK = 'bg-[#a9c4b6] bg-[linear-gradient(155deg,#6f8f80_0%,#a9c4b6_45%,#e9dcc2_100%)]'

/** 保留两张并排卡。窄窗口优先显示模型准备步骤。 */
export function SettingsPage() {
  const [about, setAbout] = useState(false)
  return (
    <div className="settings-stage">
      <div className="settings-grid">
        <article className="settings-card order-last min-[880px]:order-first">
          {about ? <AboutCard onBack={() => setAbout(false)} /> : <CapsulePreview onAbout={() => setAbout(true)} />}
        </article>
        <article className="settings-card">
          <ModelsCard />
        </article>
      </div>
    </div>
  )
}

/** 胶囊各状态的样子。背景是一块假桌面，好看清玻璃在别的窗口上的效果。 */
function CapsulePreview({ onAbout }: { onAbout: () => void }) {
  const pageActive = usePageActive()
  const [docHidden, setDocHidden] = useState(() => document.hidden)
  const [hover, setHover] = useState(false)
  const [state, setState] = useState<Preview>('recording')
  const v = VIEW[state]
  useEffect(() => {
    const on = () => setDocHidden(document.hidden)
    document.addEventListener('visibilitychange', on)
    return () => document.removeEventListener('visibilitychange', on)
  }, [])
  return (
    <Card title="胶囊" aside={<CardButton onClick={onAbout}>关于山谷</CardButton>}>
      <CardTabs aria-label="胶囊状态" options={STATES} value={state} onValueChange={(x) => setState(x as Preview)} />
      <div
        data-theme="light"
        className={`relative mt-4 min-h-[300px] flex-1 overflow-hidden rounded-[18px] ${DESK}`}
        onPointerEnter={() => setHover(true)}
        onPointerLeave={() => setHover(false)}
      >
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
        <div inert className="absolute inset-x-0 bottom-7 flex justify-center">
          <CapsuleView active={pageActive && !docHidden} animate={hover} state={v.state} text={v.text} note={v.note} />
        </div>
      </div>
    </Card>
  )
}

function AboutCard({ onBack }: { onBack: () => void }) {
  return (
    <Card title="关于" aside={<CardButton onClick={onBack}>胶囊预览</CardButton>}>
      <Row label="版本">
        <span className="text-body text-ink-2 tabular-nums">{version}</span>
      </Row>
      <Row label="识别模型" help="Cohere Transcribe 2 混合量化，常驻显卡约 1.7 GB。">
        <span className="text-body text-ink-2">Cohere Transcribe 2</span>
      </Row>
      <Row label="整理模型" help="本地 Qwen3.5-4B，用于「自然整理」和选区改写，按需加载。">
        <span className="text-body text-ink-2">Qwen3.5-4B</span>
      </Row>
      <Row label="录音">
        <span className="text-body text-ink-2">默认不保存</span>
      </Row>
      <Row label="设置和词典" help="文件保存在 %APPDATA%\local.valley.voice。使用深度润色时会发送转写与相关词典候选。">
        <span className="text-body text-ink-2">只在本机</span>
      </Row>
      <Row label="联网">
        <span className="text-body text-ink-2">下载模型、深度润色和 API 测试</span>
      </Row>
    </Card>
  )
}
