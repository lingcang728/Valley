import { useEffect, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { Analytics01Icon, ArrowDown01Icon, Mic01Icon, TransactionHistoryIcon } from '@hugeicons/core-free-icons'
import { History } from './History'
import { InsightsPage } from './Insights'
import { runPageTransition } from '@/lib/theme'
import {
  GlassMenu,
  GlassMenuContent,
  GlassMenuGroup,
  GlassMenuRadioGroup,
  GlassMenuRadioItem,
  GlassMenuTrigger,
} from '@/components/liquid-glass/glass-menu'
import { isTauri, useConfig, usePolishStatus, validateHotkey, vkName, type Mode, type PolishStatus, type Trigger } from '@/lib/config'
import { captureHotkey } from '@/lib/hotkey'
import { Envelope, HEARING_LABEL, openMeter, verdict, whisperTest, type Hearing, type WhisperTest } from '@/lib/level'
import { Card, CardButton, CardSwitch, CardTabs, Row, Stat, Tag, useCardState, useStored, type Tone } from './ui'
import { usePopup } from '@/lib/popup'
import { Deck } from './deck'

const MODES = [
  { value: 'faithful', label: '忠实听写' },
  { value: 'tidy', label: '自然整理' },
  { value: 'deep', label: '深度润色' },
] as const

// 三种模式的说明，进标题旁的问号（不在页面上铺小字）。
const MODE_HELP = `#### 忠实听写
原话照写，只去掉**嗯、呃**和口吃式重复，词典词自动改对。

#### 自然整理
本地模型去口水词、处理改口。开始时从前台窗口标题和可见文字提取候选词，辅助纠错。候选仅在本机内存中使用，不截图。**数字、否定和词典词**对不上就退回原话。

#### 深度润色
按 Typeless 风格去冗余并自动分段，调用你配的文本 API，只发文字，语音不出本机。

#### 模型
- 识别：Cohere Transcribe 2，常驻显卡，约 1.7 GB
- 自然整理：本地 Qwen3.5-4B，用到才加载，切走就释放
- 深度润色：你配的文本 API，不配就用原话`

const TRIGGERS = [
  { value: 'toggle', label: '按一下开始，再按结束' },
  { value: 'hold', label: '按住说话' },
] as const

/** 只在出问题时才挂一个状态：润色起不来、API 没配。正常的时候什么都不写。 */
function trouble(mode: Mode, s: PolishStatus, apiReady: boolean): { label: string; tone: Tone } | null {
  if (mode === 'tidy' && s.state === 'failed') return { label: '润色启动失败', tone: 'red' }
  if (mode === 'tidy' && s.state === 'loading') return { label: '润色装载中', tone: 'amber' }
  if (mode === 'deep' && !apiReady) return { label: 'API 未配置', tone: 'amber' }
  return null
}

export function DictationPage() {
  const [sub, setSub] = useState<'' | 'history' | 'insights'>('')
  const go = (next: typeof sub) => runPageTransition(() => setSub(next))
  if (sub === 'history') return <History back={() => go('')} />
  if (sub === 'insights') return <InsightsPage back={() => go('')} />
  return (
    <Deck
      id="dictation"
      cards={[
        { id: 'mode', title: '模式', render: () => <ModeCard open={go} /> },
        { id: 'hotkey', title: '快捷键', render: () => <HotkeyCard /> },
        { id: 'mic', title: '麦克风', render: () => <MicCard /> },
      ]}
    />
  )
}

// ------------------------------------------------------------------ 模式

function ModeCard({ open }: { open: (page: 'history' | 'insights') => void }) {
  const [config, patch] = useConfig()
  const polish = usePolishStatus()
  const [api, setApi] = useState({ base: config.api_base, key: config.api_key, model: config.api_model })
  const [testing, setTesting] = useState(false)
  const [testMsg, setTestMsg] = useState<{ ok: boolean; text: string } | null>(null)

  useEffect(() => setApi({ base: config.api_base, key: config.api_key, model: config.api_model }), [config.api_base, config.api_key, config.api_model])

  const apiReady = Boolean(api.base.trim() && api.model.trim())
  const save = () => void patch({ api_base: api.base.trim(), api_key: api.key.trim(), api_model: api.model.trim() })
  const test = async () => {
    save()
    setTestMsg(null)
    if (!isTauri()) return setTestMsg({ ok: false, text: '在山谷桌面端里才能测试' })
    setTesting(true)
    try {
      setTestMsg({ ok: true, text: await invoke<string>('test_polish_api', { base: api.base.trim(), key: api.key.trim(), model: api.model.trim() }) })
    } catch (e) {
      setTestMsg({ ok: false, text: String(e) })
    } finally {
      setTesting(false)
    }
  }

  const tag = trouble(config.mode, polish, apiReady)

  return (
    <Card title="模式" help={MODE_HELP} aside={<>
      {tag && <Tag tone={tag.tone}>{tag.label}</Tag>}
      {config.compare_only && <Tag tone="green">双录 · 仅记录</Tag>}
      <CardButton onClick={() => open('insights')} iconPosition="start" icon={<HugeiconsIcon icon={Analytics01Icon} />}>洞察</CardButton>
      <CardButton onClick={() => open('history')} iconPosition="start" icon={<HugeiconsIcon icon={TransactionHistoryIcon} />}>历史记录</CardButton>
    </>}>
      <CardTabs aria-label="模式" size="lg" options={MODES} value={config.mode} onValueChange={(v) => void patch({ mode: v as Mode })} />
      {config.mode === 'tidy' && polish.state === 'failed' && polish.detail && <p className="mt-1 text-body text-danger">{polish.detail}</p>}

      <div className="mt-3">
        <Row label="识别">
          <span className="text-body text-ink-2">Cohere Transcribe 2</span>
        </Row>
        <Row label="整理">
          <span className="text-body text-ink-2">{config.mode === 'faithful' ? '只去嗯、呃和重复' : config.mode === 'tidy' ? '本地 Qwen3.5-4B' : '文本 API'}</span>
        </Row>
        <Row label="联网">
          <span className="text-body text-ink-2">{config.mode === 'deep' ? '只发文字' : '不联网'}</span>
        </Row>
      </div>

      {config.mode === 'deep' && (
        <div className="well mt-4 grid grid-cols-1 gap-3 px-4 py-4 sm:grid-cols-2">
          <Field label="端点" className="sm:col-span-2" value={api.base} placeholder="https://api.openai.com/v1" onChange={(base) => setApi({ ...api, base })} onBlur={save} />
          <Field label="API Key" type="password" value={api.key} placeholder="sk-…" onChange={(key) => setApi({ ...api, key })} onBlur={save} />
          <Field label="模型" value={api.model} placeholder="deepseek-chat" onChange={(model) => setApi({ ...api, model })} onBlur={save} />
          <div className="flex items-center justify-between gap-3 sm:col-span-2">
            <span className={`min-w-0 truncate text-body ${testMsg ? (testMsg.ok ? 'text-brand-strong' : 'text-danger') : 'text-muted'}`}>{testMsg?.text}</span>
            <CardButton size="sm" disabled={testing} onClick={() => void test()}>
              {testing ? '测试中…' : '测试连通'}
            </CardButton>
          </div>
        </div>
      )}
    </Card>
  )
}

function Field({
  label,
  value,
  onChange,
  onBlur,
  placeholder,
  type = 'text',
  className = '',
}: {
  label: string
  value: string
  onChange: (v: string) => void
  onBlur: () => void
  placeholder?: string
  type?: string
  className?: string
}) {
  return (
    <label className={className}>
      <span className="mb-1.5 block text-hint font-medium text-ink-2">{label}</span>
      <input
        type={type}
        value={value}
        onChange={(e) => onChange(e.target.value)}
        onBlur={onBlur}
        placeholder={placeholder}
        className="h-10 w-full rounded-xl bg-surface px-3.5 text-body text-ink shadow-[inset_0_0_0_1px_var(--color-line-strong)] outline-none placeholder:text-faint focus:shadow-[inset_0_0_0_1.5px_var(--color-brand)]"
      />
    </label>
  )
}

// ------------------------------------------------------------------ 快捷键

function HotkeyCard() {
  const [config, patch] = useConfig()
  const [capturing, setCapturing] = useState<'talk' | 'paste' | null>(null)
  const [error, setError] = useState('')

  const change = async (which: 'talk' | 'paste') => {
    setError('')
    if (!isTauri()) return setError('在山谷桌面端里才能录快捷键')
    setCapturing(which)
    try {
      const keys = await captureHotkey()
      if (!keys.length) return
      const err = validateHotkey(keys, which === 'talk' ? config.paste_keys : config.talk_keys)
      if (err) return setError(err)
      await patch(which === 'talk' ? { talk_keys: keys } : { paste_keys: keys })
    } finally {
      setCapturing(null)
    }
  }

  return (
    <Card title="快捷键" aside={capturing && <Tag tone="amber">按下新组合，松开即完成 · Esc 取消</Tag>}>
      <CardTabs aria-label="触发方式" options={TRIGGERS} value={config.trigger} onValueChange={(v) => void patch({ trigger: v as Trigger })} />
      <div className="mt-2">
        <Row label={config.trigger === 'hold' ? '按住说话' : '开始 / 结束'}>
          <KeyCombo keys={config.talk_keys} waiting={capturing === 'talk'} />
          <CardButton size="sm" disabled={capturing !== null} onClick={() => void change('talk')}>
            更改
          </CardButton>
        </Row>
        <Row label="粘贴上一条">
          <KeyCombo keys={config.paste_keys} waiting={capturing === 'paste'} />
          <CardButton size="sm" disabled={capturing !== null} onClick={() => void change('paste')}>
            更改
          </CardButton>
        </Row>
        <Row label="晃动鼠标呼出悬浮球" help="快速左右或上下大幅晃动三个来回，球会出现在当前屏幕正中央。点球开始，再点完成，右键取消。球和快捷键录音胶囊都能按住波形拖动。原输入框失去焦点时，拖动结果条左侧可移动，点展开查看全文。">
          <CardSwitch checked={config.shake_ball} onChange={(v) => void patch({ shake_ball: v })} />
        </Row>
        <Row label="选中文字后语音改写" help="在输入框里选中文字，停留一秒后点屏幕中央的「改写」，也可直接按说话键。复制、右键或滚动会取消提示。说「改得正式一点」「精简成三点」或「翻译成英文」。只用本地模型。无法验证选区的编辑器不显示改写球，没看到「改写」时按 Esc 取消。">
          <CardSwitch checked={config.rewrite_selection} onChange={(v) => void patch({ rewrite_selection: v })} />
        </Row>
        <Row label="处理中按 Esc 直接用原话" help="开启后，普通听写整理时按 Esc 会写入识别原文。选区改写时 Esc 始终取消。">
          <CardSwitch checked={config.esc_raw} onChange={(v) => void patch({ esc_raw: v })} />
        </Row>
      </div>
      {error && <p className="mt-2 text-body text-danger">{error}</p>}
    </Card>
  )
}

function KeyCombo({ keys, waiting }: { keys: number[]; waiting: boolean }) {
  if (waiting) return <span className="text-body text-muted">请按键…</span>
  if (!keys.length) return <Tag>未设置</Tag>
  return (
    <span className="flex items-center gap-1.5">
      {keys.map((k, i) => (
        <kbd key={`${k}-${i}`}>{vkName(k)}</kbd>
      ))}
    </span>
  )
}

// ------------------------------------------------------------------ 麦克风

interface Device {
  id: string
  rawLabel: string
  name: string
}

/** 「麦克风阵列 (Senary Audio)」只留「麦克风阵列」；完整名字同步给后端按名字找设备。 */
function toDevices(list: MediaDeviceInfo[]): Device[] {
  return list
    .filter((d) => d.kind === 'audioinput' && d.deviceId && d.deviceId !== 'default' && d.deviceId !== 'communications')
    .map((d, i) => ({ id: d.deviceId, rawLabel: d.label, name: d.label.replace(/\s*\([^()]*(\([^()]*\))?[^()]*\)\s*$/, '') || `输入设备 ${i + 1}` }))
}

const isRelay = (d: Device) => /relay|cable\s+output/i.test(d.rawLabel)
type Phase = 'idle' | 'quiet' | 'speak'

function MicCard() {
  const { centered } = useCardState()
  const [config, patch] = useConfig()
  const [devices, setDevices] = useState<Device[]>([])
  const [deviceId, setDeviceId] = useStored<string>('deviceId', '')
  const [test, setTest] = useStored<WhisperTest | null>('whisperTest', null)
  const meter = useRef<HTMLDivElement>(null)
  const menu = usePopup()
  const [hearing, setHearing] = useState<Hearing>('silent')
  const [phase, setPhase] = useState<Phase>('idle')
  const [error, setError] = useState('')
  const stopRef = useRef<(() => void) | null>(null)
  const generation = useRef(0)
  const rec = useRef<{ phase: Phase; quiet: number[]; speak: number[] }>({ phase: 'idle', quiet: [], speak: [] })

  const listen = async (id: string, auto = true) => {
    const token = ++generation.current
    rec.current.phase = 'idle'
    setPhase('idle')
    stopRef.current?.()
    stopRef.current = null
    setError('')
    const env = new Envelope()
    try {
      const close = await openMeter(id || undefined, (db, dt) => {
        if (token !== generation.current) return
        paintMeter(meter.current, env.push(db, dt))
        setHearing(env.hearing)
        const r = rec.current
        if (r.phase === 'quiet') r.quiet.push(db)
        if (r.phase === 'speak') r.speak.push(db)
      })
      if (token !== generation.current) return close()
      stopRef.current = close
      const list = toDevices(await navigator.mediaDevices.enumerateDevices())
      if (token !== generation.current) return
      setDevices(list)
      // 只在进卡片时按设置自动选设备；手动选过就听用户的。
      const want = auto && (config.pin_relay ? list.find(isRelay) : list.find((d) => d.rawLabel === config.mic))
      if (want && want.id !== id) {
        setDeviceId(want.id)
      }
    } catch (e) {
      if (token === generation.current) setError(e instanceof Error ? `打不开这个输入设备：${e.message}` : '打不开这个输入设备')
    }
  }

  useEffect(() => {
    const stop = () => {
      generation.current++
      stopRef.current?.()
      stopRef.current = null
      rec.current.phase = 'idle'
    }
    // 翻到这张卡后停稳 350ms 再开麦克风：翻卡途中开设备（getUserMedia + AudioContext + 枚举设备）会和翻卡动画抢主线程。
    let timer = 0
    const sync = () => {
      clearTimeout(timer)
      if (centered && !document.hidden) {
        timer = window.setTimeout(() => void listen(deviceId), 350)
      } else {
        stop()
        setPhase('idle')
        paintMeter(meter.current, 0)
        setHearing('silent')
      }
    }
    sync()
    document.addEventListener('visibilitychange', sync)
    return () => {
      clearTimeout(timer)
      document.removeEventListener('visibilitychange', sync)
      stop()
    }
  }, [centered, deviceId, config.pin_relay, config.mic])

  const pick = (id: string) => {
    setDeviceId(id)
    const d = devices.find((x) => x.id === id)
    void patch({ mic: d?.rawLabel ?? '', ...(!d || !isRelay(d) ? { pin_relay: false } : {}) })
  }

  const runTest = async () => {
    const token = generation.current
    rec.current = { phase: 'quiet', quiet: [], speak: [] }
    setPhase('quiet')
    await new Promise((r) => setTimeout(r, 2000))
    if (token !== generation.current) return
    rec.current.phase = 'speak'
    setPhase('speak')
    await new Promise((r) => setTimeout(r, 4000))
    if (token !== generation.current) return
    rec.current.phase = 'idle'
    setPhase('idle')
    const r = whisperTest(rec.current.quiet, rec.current.speak)
    if ('error' in r) setError(r.error)
    else setTest(r)
  }

  const current = devices.find((d) => d.id === deviceId)
  const fallbackMic = config.mic ? config.mic.replace(/\s*\([^()]*(\([^()]*\))?[^()]*\)\s*$/, '') : '系统默认'
  const shownMic = current?.name ?? fallbackMic
  const relay = devices.find(isRelay)
  const v = test && verdict(test)

  const triggerLabel = (
    <>
      <HugeiconsIcon icon={Mic01Icon} />
      <span className="max-w-56 truncate">{shownMic}</span>
      <HugeiconsIcon icon={ArrowDown01Icon} />
    </>
  )

  return (
    <Card title="麦克风" aside={<HearingDot hearing={hearing} />}>
      <div ref={meter} className="flex h-11 items-center gap-[3px]" aria-hidden>{meterBars}</div>

      <div className="mt-3">
        <Row label="输入设备">
          <GlassMenu {...menu}>
            <GlassMenuTrigger className="glass-fallback">{triggerLabel}</GlassMenuTrigger>
            <GlassMenuContent side="bottom" align="end" className="min-w-72">
              <GlassMenuGroup>
                <GlassMenuRadioGroup value={deviceId} onValueChange={pick}>
                  <GlassMenuRadioItem value="">系统默认</GlassMenuRadioItem>
                  {devices.map((d) => (
                    <GlassMenuRadioItem key={d.id} value={d.id}>
                      <span className="truncate">{d.name}</span>
                    </GlassMenuRadioItem>
                  ))}
                </GlassMenuRadioGroup>
              </GlassMenuGroup>
            </GlassMenuContent>
          </GlassMenu>
        </Row>
        <Row label="固定用 Relay" help={relay ? `已连接「${relay.name}」。开着时插拔后也优先用它，不跳回系统默认。` : '接上名字带 Relay 的麦克风后，开着时总是优先用它，插拔后不跳回系统默认。'}>
          <CardSwitch
            checked={config.pin_relay}
            onChange={(on) => {
              void patch({ pin_relay: on })
              if (on && relay) {
                setDeviceId(relay.id)
              }
            }}
          />
        </Row>
        <Row
          label="轻声测试"
          help="先安静 2 秒，再用平时的轻声说一句。这里测量说话时的电平与底噪之差。识别效果请用实际听写结果判断。"
        >
          {phase === 'quiet' && <span className="text-body text-ink">保持安静…</span>}
          {phase === 'speak' && <span className="text-body text-ink">现在轻声说一句…</span>}
          {phase === 'idle' && v && <Tag tone={v.tone}>{v.label}</Tag>}
          <CardButton size="sm" disabled={phase !== 'idle'} onClick={() => void runTest()}>
            {test ? '再测一次' : '开始'}
          </CardButton>
        </Row>
      </div>

      {test && phase === 'idle' && (
        <div className="mt-2 grid grid-cols-3 gap-3">
          <Stat label="底噪" value={`${test.floor.toFixed(0)} dB`} />
          <Stat label="轻声" value={`${test.speech.toFixed(0)} dB`} />
          <Stat label="高出" value={`${(test.speech - test.floor).toFixed(0)} dB`} tone="brand" />
        </div>
      )}
      {error && <p className="mt-3 text-body text-danger">{error}</p>}
    </Card>
  )
}

function HearingDot({ hearing }: { hearing: Hearing }) {
  const color = hearing === 'normal' ? 'bg-brand' : hearing === 'faint' ? 'bg-sun' : 'bg-faint/50'
  return (
    <span className="flex items-center gap-2">
      <span className={`size-2 rounded-full transition-colors duration-300 ${color}`} />
      <span className="w-12 text-right">{HEARING_LABEL[hearing]}</span>
    </span>
  )
}

/**
 * 电平：一排和胶囊同样细的竖条，从左往右按电平点亮，越往右越高、颜色从浅山谷绿暖到一点晨光。
 * 采用 transform: scaleY 纯 GPU 合成，零布局回流。
 */
const meterBars = Array.from({ length: 64 }, (_, i) => {
  const at = (i + 0.5) / 64
  return <span key={i} className="meter-bar h-full flex-1 origin-center rounded-full" style={{
    '--height': (0.3 + 0.7 * Math.sin(at * Math.PI / 2)).toFixed(3),
    '--mix': Math.round(at ** 1.6 * 100) + '%',
  } as React.CSSProperties} />
})

function paintMeter(root: HTMLDivElement | null, level: number) {
  if (!root) return
  const old = Number(root.dataset.lit ?? 0)
  const next = Math.round(level * 64)
  if (old === next) return
  for (let i = Math.min(old, next); i < Math.max(old, next); i++) {
    root.children[i]?.classList.toggle('lit', i < next)
  }
  root.dataset.lit = String(next)
}
