import { useEffect, useId, useRef, useState } from 'react'
import { flushSync } from 'react-dom'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import { Add01Icon, Cancel01Icon, CheckmarkCircle02Icon, Delete02Icon, Mic01Icon } from '@hugeicons/core-free-icons'
import { SegmentTrack, type SegmentItem } from '@alightjs/react'
import { CardDeck, type CardDeckCard } from '@alightjs/react/experimental'
import { CapsuleView, type CapsuleState } from '@/capsule/CapsuleView'
import { toast } from '@/components/Toast'
import {
  isTauri,
  POLISH_STYLE_LABEL,
  useConfig,
  validateHotkey,
  vkName,
  type AppStyleRule,
  type Config,
  type Mode,
  type PolishStyle,
  type Trigger,
  type TypelessMode,
  type CloudWhen,
} from '@/lib/config'
import { captureHotkey } from '@/lib/hotkey'
import { Envelope, HEARING_LABEL, openMeter, verdict, whisperTest, type Hearing, type WhisperTest } from '@/lib/level'
import catalog from '../../../scripts/models.json'
import { ModelRow, useAsrModel } from './ModelsCard'
import { ActionButton, CardSwitch, Help, Row, SelectMenu, Stat, Tag, TextInput, useStored, type Tone } from './ui'

type SettingCardId = 'mode' | 'hotkey' | 'mic' | 'capsule' | 'system'

interface SettingCard extends CardDeckCard {
  id: SettingCardId
  subtitle: string
  help?: string
}

interface AppInfo {
  version: string
  rev: string
  diag: boolean
  typeless_installed: boolean
}

const MODES: SegmentItem<Mode>[] = [
  { value: 'faithful', label: '忠实听写' },
  { value: 'deep', label: '整理' },
]

const TRIGGERS: SegmentItem<Trigger>[] = [
  { value: 'toggle', label: '按一下开始，再按结束', short: '点按切换' },
  { value: 'hold', label: '按住说话' },
]

type Preview = 'recording' | 'processing' | 'nothing' | 'toast' | 'error' | 'card'

const CAPSULE_STATES: SegmentItem<Preview>[] = [
  { value: 'recording', label: '录音' },
  { value: 'processing', label: '处理中' },
  { value: 'nothing', label: '没听到' },
  { value: 'toast', label: '无输入框' },
  { value: 'error', label: '写不进去' },
  { value: 'card', label: '结果卡' },
]

const CAPSULE_VIEW: Record<Preview, { state: CapsuleState; text: string; note: string }> = {
  recording: { state: 'listening', text: '', note: '' },
  processing: { state: 'working', text: '', note: '整理中' },
  nothing: { state: 'error', text: '没有听到说话', note: '' },
  toast: { state: 'toast', text: '无输入框 · 已复制 · Ctrl+V', note: '' },
  error: { state: 'error', text: '写不进去，点右边复制', note: '' },
  card: {
    state: 'card',
    note: '窗口已切换 · 已复制',
    text: '这是一段较长的听写结果预览：当焦点不在输入框或松键后切换了窗口，山谷会安全写入剪贴板，并展示这张清晰、不爆框、支持弹性展开的结果卡。',
  },
}

const TYPELESS_LABELS: Record<TypelessMode, string> = {
  off: '仅用山谷',
  shadow: '隐藏跟录',
  both: '同时显示',
}

const CLOUD_MODES: { value: CloudWhen; label: string }[] = [
  { value: 'off', label: '不用' },
  { value: 'auto', label: '太慢时' },
  { value: 'always', label: '一直用' },
]

const CLOUD_WAITS = [
  { value: '1500', label: '1.5 秒' },
  { value: '1800', label: '1.8 秒' },
  { value: '2500', label: '2.5 秒' },
]

const CLOUD_HELP = `#### 太慢时
平时用本地识别。松键后超过设定时间还没认出来，就把这段录音发给阿里千问，两边**谁先好用谁**，胶囊会写「转云端」。话说得越长等得越久，30 秒的话多等约 2 秒。忠实听写不会自动联网。

已经认出来、只是 DeepSeek 整理慢时，不发录音：再等一会儿，还没好就先给你原话。

#### 一直用
每段都发给千问，连不上时退回本地识别。

云端的字不经过 DeepSeek，只按词典替换，快捷短语照常能用。官网价每秒 0.0002 元，一分钟约 1 分钱。

在 [千问控制台](https://platform.qianwenai.com/home/api-keys) 创建 API Key，地域选华北2（北京）。`

const MODE_HELP = `#### 忠实听写
完全在本机：原话照写，只去掉**嗯、呃**和口吃式重复，词典词自动改对。

#### 整理
去口水词、处理改口、自动分段。录音时会多次读取前台窗口文字，取最多 6000 字，连同转写和候选词发给 DeepSeek API。没填 API Key 或断网时用原话，胶囊上会提示。双录时 Typeless 独立处理语音。

#### 云端识别
默认只在本地认得太慢时接手，把这段录音发给阿里千问。云端的字不经过 DeepSeek，只按词典替换。

#### 模型
识别：${catalog.asr.name}（本地 CUDA 12 显卡运行，约 1.64 GB）。
整理：DeepSeek API（默认 \`deepseek-flash\`）。`

const TYPELESS_HELP_BASE = `#### 仅用山谷
独立使用山谷，不与 Typeless 共用说话键、不干预它的界面与粘贴，也不自动后台同步历史。

#### 隐藏跟录
与 Typeless 共用说话键与触发方式。山谷自动隐藏 Typeless 录音条（改在胶囊左侧显示小圆点）并拦下它晚到的重复粘贴，只让山谷上屏，后台自动同步记录供「双录对照」。

#### 同时显示
与 Typeless 共用说话键，**不隐藏**对方录音条、**不拦截**对方粘贴，方便同时查看两边结果（在普通单一输入框里两边都会写入）。`

const AUDIO_HELP = `山谷历史库只存文字与诊断统计，不存音频。

**不保存**：识别完成后立即丢弃原音，最省空间也最隐私。
**仅留最近一条**：在本地日志目录覆盖保留最近一次录音（\`diag-last.wav\`，超过 3 分钟不留）和按键诊断，方便排查识别问题。`

const DATA_HELP = `配置、词典与历史均存在 \`%APPDATA%\\local.valley.voice\`（API Key 用当前 Windows 账户加密，拷到别的电脑打不开）。

「忠实听写」不联网，除非你把云端识别设成「一直用」。「整理」模式会调用 DeepSeek API。填了千问 Key 后，云端识别接手时会把那段录音发给阿里千问；没填就不上传录音。测试连通和首次下载模型也会联网。`

/** 假桌面：胶囊浮在一张风景色上，好看清玻璃在别的窗口上的样子（全站唯一允许的裸色值）。 */
const DESK = 'bg-[#a9c4b6] bg-[linear-gradient(155deg,#6f8f80_0%,#a9c4b6_45%,#e9dcc2_100%)]'

const CARDS: readonly SettingCard[] = [
  { id: 'mode', title: '模式与模型', subtitle: '听写模式、应用风格与 DeepSeek 整理', tone: '#2c7a5f', narrow: true, help: MODE_HELP },
  { id: 'hotkey', title: '快捷键与悬浮球', subtitle: '说话键、粘贴上一条与晃动鼠标呼出', tone: '#5c96c9', narrow: true },
  { id: 'mic', title: '麦克风', subtitle: '输入设备选择、实时电平与轻声测试', tone: '#c49642', narrow: true },
  { id: 'capsule', title: '胶囊预览', subtitle: '假桌面上的 6 态胶囊与结果卡预览', tone: '#3a8872', narrow: true },
  { id: 'system', title: '系统与关于', subtitle: '开机自启、Typeless 协同、历史与版本', tone: '#6c7c84', narrow: true },
]

const DECK_LABELS = {
  stackLabel: '设置卡组',
  previous: '上一张',
  next: '下一张',
  close: '收起并返回大卡片',
  goTo: (index: number, total: number) => `第 ${index} / ${total} 张`,
  dragHint: '按住卡头左右拖动可切换卡片',
  unbox: '展开全部',
  collapse: '收起成卡叠',
  listLabel: '全部设置分组',
}

const COVER_LABELS = {
  label: '设置卡片，左右拖动切换，点击打开',
  previous: '上一张',
  next: '下一张',
  open: (title: string) => `打开「${title}」`,
  position: (index: number, total: number) => `${index} / ${total}`,
}

function shortMicName(raw: string): string {
  if (!raw) return '系统默认'
  return raw.replace(/\s*\([^()]*(\([^()]*\))?[^()]*\)\s*$/, '') || raw
}

export function SettingsPage({ live = true }: { live?: boolean }) {
  const [config, patch] = useConfig()
  const [activeId, setActiveId] = useState<SettingCardId | null>(null)
  const [info, setInfo] = useState<AppInfo | null>(null)
  const [diag, setDiag] = useState(false)
  const [whisper] = useStored<WhisperTest | null>('whisperTest', null)
  const [deviceId] = useStored<string>('deviceId', '')
  const asr = useAsrModel()
  const wrapRef = useRef<HTMLDivElement | null>(null)

  useEffect(() => {
    // 只保留左右翻滚大卡片（Coverflow），清掉旧的 Wallet 叠层记录。
    try { localStorage.removeItem('valley.settings.deck') } catch {}
  }, [])

  useEffect(() => {
    if (!isTauri()) return
    void invoke<AppInfo>('get_app_info')
      .then((res) => {
        setInfo(res)
        setDiag(res.diag)
      })
      .catch(() => {})
  }, [])

  const apiReady = Boolean(config.api_base.trim() && config.api_model.trim() && config.api_key.trim())
  const asrInstalled = Boolean(
    asr.status &&
    (asr.status.weight === 'installed' || asr.status.weight === 'different') &&
    !asr.status.missingEngine.length,
  )

  const quickBadge = (card: SettingCard) => {
    if (card.id === 'mode') {
      if (config.mode === 'deep' && !apiReady) return <Tag tone="amber">未填 Key</Tag>
      return <Tag tone="green">{config.mode === 'deep' ? '整理' : '忠实听写'}</Tag>
    }
    if (card.id === 'hotkey') {
      return <Tag>{config.trigger === 'hold' ? '按住说话' : '点按切换'}</Tag>
    }
    if (card.id === 'mic') {
      const v = whisper && verdict(whisper)
      return v ? <Tag tone={v.tone}>{v.label}</Tag> : <Tag>{shortMicName(config.mic)}</Tag>
    }
    if (card.id === 'capsule') {
      return <Tag tone="green">6 态预览</Tag>
    }
    return <Tag>{TYPELESS_LABELS[config.typeless_mode]}</Tag>
  }

  const renderFace = (card: SettingCard, centered: boolean) => (
    <div className="valley-cover-face">
      <div className="pr-24">
        <div className="truncate text-[22px] font-semibold tracking-tight text-ink">{card.title}</div>
        <p className="mt-1 truncate text-hint text-muted">{card.subtitle}</p>
      </div>
      <CoverSummary
        id={card.id}
        centered={live && centered && activeId === null}
        config={config}
        deviceId={deviceId}
        apiReady={apiReady}
        asrInstalled={asrInstalled}
        whisper={whisper}
        info={info}
        diag={diag}
      />
    </div>
  )

  const renderHead = (card: SettingCard, expanded: boolean) => (
    <div className="flex min-w-0 items-center gap-2.5">
      <div className="min-w-0">
        <div className="truncate text-[18px] font-semibold tracking-tight text-ink">{card.title}</div>
        {!expanded && <div className="truncate text-meta text-muted">{card.subtitle}</div>}
      </div>
      {expanded && card.help && <Help title={card.title}>{card.help}</Help>}
    </div>
  )

  const renderBody = (card: SettingCard) => {
    if (card.id === 'mode') return <ModeBody config={config} patch={patch} />
    if (card.id === 'hotkey') return <HotkeyBody config={config} patch={patch} />
    if (card.id === 'mic') return <MicBody active={live && activeId === 'mic'} config={config} patch={patch} />
    if (card.id === 'capsule') return <CapsulePreviewBody />
    return (
      <SystemBody
        config={config}
        patch={patch}
        info={info}
        diag={diag}
        onDiagChange={(next, updatedInfo) => {
          setDiag(next)
          if (updatedInfo) setInfo(updatedInfo)
        }}
      />
    )
  }

  return (
    <div ref={wrapRef} className="valley-settings-wrap">
      <CardDeck
        cards={CARDS}
        activeId={activeId}
        defaultLayout="cover"
        warmExclude={['mic']}
        labels={DECK_LABELS}
        coverflowLabels={COVER_LABELS}
        scroller={() => wrapRef.current?.closest('.page-layer') as HTMLElement | null}
        flightHost={() => document.body}
        outsideIgnore=".topbar, .al-pop-layer, .al-glass-menu"
        onOpen={(id) => {
          flushSync(() => setActiveId(id as SettingCardId))
        }}
        onClose={() => {
          flushSync(() => setActiveId(null))
        }}
        onChange={(id, done) => {
          flushSync(() => setActiveId(id as SettingCardId))
          done()
        }}
        renderFace={renderFace}
        renderHead={renderHead}
        renderBody={renderBody}
        renderQuick={quickBadge}
      />
    </div>
  )
}

function CoverSummary({
  id,
  centered,
  config,
  deviceId,
  apiReady,
  asrInstalled,
  whisper,
  info,
  diag,
}: {
  id: SettingCardId
  centered: boolean
  config: Config
  deviceId: string
  apiReady: boolean
  asrInstalled: boolean
  whisper: WhisperTest | null
  info: AppInfo | null
  diag: boolean
}) {
  if (id === 'mode') {
    return (
      <div className="well flex flex-1 flex-col justify-center space-y-3 px-4 py-3.5 text-hint text-ink-2">
        <div className="flex items-center justify-between gap-3">
          <span className="text-meta text-muted">本地识别</span>
          <span className="flex items-center gap-1.5 font-medium text-ink">
            {catalog.asr.name}
            {asrInstalled && <HugeiconsIcon icon={CheckmarkCircle02Icon} size={16} className="text-brand-strong" />}
          </span>
        </div>
        <div className="h-px bg-line" />
        <div className="flex items-center justify-between gap-3">
          <span className="text-meta text-muted">云端整理</span>
          <span className="truncate font-medium text-ink">
            {config.mode === 'faithful' ? '纯本地 · 仅去口癖' : apiReady ? `DeepSeek · ${config.api_model}` : '未填 Key · 暂用原话'}
          </span>
        </div>
        <div className="h-px bg-line" />
        <div className="flex items-center justify-between gap-3">
          <span className="text-meta text-muted">云端识别</span>
          <span className="truncate font-medium text-ink">
            {config.cloud_when === 'off'
              ? '不用'
              : !config.cloud_key.trim()
                ? '未填 Key'
                : config.cloud_when === 'always'
                  ? '一直用 · 千问'
                  : `${config.cloud_after_ms / 1000} 秒没出字就接手`}
          </span>
        </div>
        <div className="h-px bg-line" />
        <div className="flex items-center justify-between gap-3">
          <span className="text-meta text-muted">应用风格</span>
          <span className="text-meta text-ink-2">
            {config.mode === 'deep'
              ? (config.app_styles_enabled ? `已启用 · ${config.app_rules.length} 组规则` : '已关闭（统一通用）')
              : '纯本地模式不适用'}
          </span>
        </div>
      </div>
    )
  }
  if (id === 'hotkey') {
    return (
      <div className="well flex flex-1 flex-col justify-center space-y-3 px-4 py-3.5 text-hint text-ink-2">
        <div className="flex items-center justify-between gap-3">
          <span className="text-meta text-muted">{config.trigger === 'hold' ? '按住说话' : '开始 / 结束'}</span>
          <KeyCombo keys={config.talk_keys} waiting={false} />
        </div>
        <div className="h-px bg-line" />
        <div className="flex items-center justify-between gap-3">
          <span className="text-meta text-muted">粘贴上一条</span>
          <KeyCombo keys={config.paste_keys} waiting={false} />
        </div>
        <div className="h-px bg-line" />
        <div className="flex items-center justify-between text-meta text-muted">
          <span>晃动鼠标悬浮球：<strong className="font-medium text-ink">{config.shake_ball ? '已开启' : '已关闭'}</strong></span>
          <span>Esc 用原话：<strong className="font-medium text-ink">{config.esc_raw ? '开' : '关'}</strong></span>
        </div>
      </div>
    )
  }
  if (id === 'mic') {
    return <MicCoverSummary active={centered} config={config} deviceId={deviceId} whisper={whisper} />
  }
  if (id === 'capsule') {
    return <CapsuleCoverCarousel active={centered} />
  }
  return (
    <div className="well flex flex-1 flex-col justify-center space-y-2.5 px-4 py-3 text-hint text-ink-2">
      <div className="flex items-center justify-between gap-3">
        <span className="text-meta text-muted">开机自启动</span>
        <Tag tone={config.autostart ? 'green' : 'neutral'}>{config.autostart ? '已开启' : '已关闭'}</Tag>
      </div>
      <div className="h-px bg-line" />
      <div className="flex items-center justify-between gap-3">
        <span className="text-meta text-muted">Typeless 协同</span>
        <Tag tone={config.typeless_mode === 'off' ? 'neutral' : 'green'}>{TYPELESS_LABELS[config.typeless_mode]}</Tag>
      </div>
      <div className="h-px bg-line" />
      <div className="flex items-center justify-between gap-3">
        <span className="text-meta text-muted">改词记住 / 历史 / 录音</span>
        <span className="flex items-center gap-1.5">
          <Tag tone={config.learn ? 'green' : 'neutral'}>{config.learn ? '自动记词' : '关记词'}</Tag>
          <Tag>{config.keep_history ? '记文字' : '不记'}</Tag>
          <Tag tone={diag ? 'amber' : 'neutral'}>{diag ? '留近一条' : '不存音'}</Tag>
        </span>
      </div>
      <div className="h-px bg-line" />
      <div className="flex items-center justify-between text-meta text-muted">
        <span>版本 <strong className="font-medium text-ink tabular-nums">{info ? info.version : '0.1.0-preview.3'}</strong></span>
        <span>本机 · 仅整理联网</span>
      </div>
    </div>
  )
}

const STORY_MS = 2600

/** 胶囊封面 6 态自动轮换 + 底部 6 根横条进度条（居中展示时运行，翻走或打开后自动暂停）。 */
function CapsuleCoverCarousel({ active }: { active: boolean }) {
  const [idx, setIdx] = useState(0)

  useEffect(() => {
    if (!active) return
    const timer = window.setInterval(() => {
      setIdx((n) => (n + 1) % CAPSULE_STATES.length)
    }, STORY_MS)
    return () => window.clearInterval(timer)
  }, [active])

  const item = CAPSULE_STATES[idx] ?? CAPSULE_STATES[0]!
  const v = CAPSULE_VIEW[item.value]
  const isCard = v.state === 'card'

  return (
    <div data-theme="light" className={`relative flex min-h-[156px] flex-1 flex-col justify-end overflow-hidden rounded-2xl pb-2.5 ${DESK}`}>
      <div className="pointer-events-none absolute top-3 left-3.5 w-[46%] rounded-xl bg-white/92 p-2.5 shadow-md">
        <div className="mb-1.5 flex gap-1">
          <span className="size-1.5 rounded-full bg-rose-300" />
          <span className="size-1.5 rounded-full bg-amber-300" />
          <span className="size-1.5 rounded-full bg-emerald-300" />
        </div>
        <div className="h-1.5 w-16 rounded-full bg-neutral-300" />
        <div className="mt-1.5 h-1.5 w-10 rounded-full bg-neutral-200" />
      </div>
      <div className="pointer-events-none absolute top-5 right-3.5 w-[35%] rounded-xl bg-neutral-900/85 p-2 font-mono text-[10px] leading-4 text-neutral-200 shadow-md">
        $ gh run list
        <br />✓ build · main
      </div>
      <div className="pointer-events-none relative z-10 mb-2.5 flex flex-col items-center gap-1.5">
        <div className={isCard ? 'origin-bottom scale-[0.76]' : 'origin-bottom scale-[0.92]'}>
          <CapsuleView state={v.state} text={v.text} note={v.note} active animate={active} preview />
        </div>
      </div>
      <div className="relative z-10 flex flex-col gap-1">
        <div className="capsule-story-bars" aria-hidden="true">
          {CAPSULE_STATES.map((s, i) => (
            <span key={s.value} className="capsule-story-bar">
              {i < idx && <span className="capsule-story-fill" />}
              {i === idx && (
                <span
                  key={`${s.value}-${active}`}
                  className="capsule-story-fill"
                  style={
                    active
                      ? { animation: `capsule-story-progress ${STORY_MS}ms linear both` }
                      : { transform: 'scaleX(1)' }
                  }
                />
              )}
            </span>
          ))}
        </div>
      </div>
    </div>
  )
}

const coverMeterBars = Array.from({ length: 40 }, (_, i) => {
  const at = (i + 0.5) / 40
  return (
    <span
      key={i}
      className="meter-bar h-full flex-1 origin-center rounded-full"
      style={{
        '--height': (0.32 + 0.68 * Math.sin((at * Math.PI) / 2)).toFixed(3),
        '--mix': Math.round(at ** 1.6 * 100) + '%',
      } as React.CSSProperties}
    />
  )
})

function paintCoverMeter(root: HTMLDivElement | null, level: number) {
  if (!root) return
  const old = Number(root.dataset.lit ?? 0)
  const next = Math.round(level * 40)
  if (old === next) return
  for (let i = Math.min(old, next); i < Math.max(old, next); i++) {
    root.children[i]?.classList.toggle('lit', i < next)
  }
  root.dataset.lit = String(next)
}

/** 麦克风封面卡实时动态电平：仅在卡片停稳居中时采音，翻走或离开设置页自动释放设备。 */
function MicCoverSummary({
  active,
  config,
  deviceId,
  whisper,
}: {
  active: boolean
  config: Config
  deviceId: string
  whisper: WhisperTest | null
}) {
  const meterRef = useRef<HTMLDivElement>(null)
  const [hearing, setHearing] = useState<Hearing>('silent')
  const stopRef = useRef<(() => void) | null>(null)
  const genRef = useRef(0)

  useEffect(() => {
    const stop = () => {
      genRef.current++
      stopRef.current?.()
      stopRef.current = null
    }
    let timer = 0
    const sync = () => {
      clearTimeout(timer)
      if (active && !document.hidden) {
        timer = window.setTimeout(() => {
          const token = ++genRef.current
          const env = new Envelope()
          void openMeter(config.mic ? (deviceId || undefined) : undefined, (db, dt) => {
            if (token !== genRef.current) return
            paintCoverMeter(meterRef.current, env.push(db, dt))
            setHearing(env.hearing)
          })
            .then((close) => {
              if (token !== genRef.current) close()
              else stopRef.current = close
            })
            .catch(() => {})
        }, 320)
      } else {
        stop()
        paintCoverMeter(meterRef.current, 0)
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
  }, [active, deviceId, config.mic])

  const snr = whisper ? `${(whisper.speech - whisper.floor).toFixed(0)} dB` : null

  return (
    <div className="well flex flex-1 flex-col justify-between gap-3 px-4 py-4 text-hint text-ink-2">
      <div className="flex flex-1 items-center gap-3">
        <div ref={meterRef} className="flex h-14 flex-1 items-center gap-[3px]" aria-hidden>
          {coverMeterBars}
        </div>
        <HearingDot hearing={hearing} />
      </div>
      {whisper && (
        <div className="grid grid-cols-3 gap-2 text-center tabular-nums">
          <div className="rounded-xl bg-surface/60 px-2 py-1.5">
            <div className="text-meta text-muted">底噪</div>
            <div className="text-hint font-semibold text-ink">{whisper.floor.toFixed(0)} dB</div>
          </div>
          <div className="rounded-xl bg-surface/60 px-2 py-1.5">
            <div className="text-meta text-muted">轻声</div>
            <div className="text-hint font-semibold text-ink">{whisper.speech.toFixed(0)} dB</div>
          </div>
          <div className="rounded-xl bg-brand-soft/80 px-2 py-1.5">
            <div className="text-meta text-brand-strong/80">高出</div>
            <div className="text-hint font-semibold text-brand-strong">{snr}</div>
          </div>
        </div>
      )}
      <div className="flex items-center justify-between gap-3 border-t border-line pt-2.5 text-meta">
        <span className="flex min-w-0 items-center gap-1.5 font-medium text-ink">
          <HugeiconsIcon icon={Mic01Icon} size={15} className="shrink-0 text-brand" />
          <span className="truncate">{shortMicName(config.mic)}</span>
        </span>
        <span className="shrink-0 text-muted">
          {whisper ? '实时采音中 · 点击展开测试' : '实时采音中 · 点击做轻声测试'}
        </span>
      </div>
    </div>
  )
}

// ------------------------------------------------------------------ 1. 模式与模型

function trouble(mode: Mode, apiReady: boolean): { label: string; tone: Tone } | null {
  if (mode === 'deep' && !apiReady) return { label: '未填 DeepSeek Key，暂用原话', tone: 'amber' }
  return null
}

/** 哪些东西会发到网上，和实际行为对齐。 */
function netUse(config: Config): string {
  const keyed = Boolean(config.cloud_key.trim())
  if (keyed && config.cloud_when === 'always') return '录音'
  if (config.mode === 'faithful') return '不联网'
  return keyed && config.cloud_when === 'auto' ? '转写、候选词、窗口文字，太慢时加录音' : '转写、候选词和窗口文字'
}

function ModeBody({ config, patch }: { config: Config; patch: (p: Partial<Config>) => Promise<Config> }) {
  const [api, setApi] = useState({ base: config.api_base, key: config.api_key, model: config.api_model })
  const [testing, setTesting] = useState(false)
  const [testMsg, setTestMsg] = useState<{ ok: boolean; text: string } | null>(null)

  useEffect(
    () => setApi({ base: config.api_base, key: config.api_key, model: config.api_model }),
    [config.api_base, config.api_key, config.api_model],
  )

  const apiReady = Boolean(api.base.trim() && api.model.trim() && api.key.trim())
  const save = () => void patch({ api_base: api.base.trim(), api_key: api.key.trim(), api_model: api.model.trim() })
  const test = async () => {
    save()
    setTestMsg(null)
    if (!isTauri()) return setTestMsg({ ok: false, text: '在山谷桌面端里才能测试' })
    setTesting(true)
    try {
      setTestMsg({
        ok: true,
        text: await invoke<string>('test_polish_api', {
          base: api.base.trim(),
          key: api.key.trim(),
          model: api.model.trim(),
        }),
      })
    } catch (e) {
      setTestMsg({ ok: false, text: String(e) })
    } finally {
      setTesting(false)
    }
  }

  const tag = trouble(config.mode, apiReady)

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center gap-3">
        <SegmentTrack
          variant="inset"
          ariaLabel="听写模式"
          items={MODES}
          value={config.mode}
          onChange={(v) => void patch({ mode: v })}
        />
        {tag && <Tag tone={tag.tone}>{tag.label}</Tag>}
      </div>

      <div>
        <ModelRow
          label="识别模型"
          help="Cohere Transcribe 2.0 混合量化模型（约 1.64 GB），需支持 CUDA 12 的 NVIDIA 显卡。首次使用点「下载」自动安装运行库与模型，就绪后显示绿色勾勾。"
        />
        <Row label="整理">
          <span className="text-body text-ink-2">{config.mode === 'faithful' ? '只去嗯、呃和重复' : 'DeepSeek API'}</span>
        </Row>
        <Row label="联网">
          <span className="text-body text-ink-2">{netUse(config)}</span>
        </Row>
      </div>

      {config.mode === 'deep' && (
          <div className="well grid grid-cols-1 gap-3.5 px-4 py-4 sm:grid-cols-2">
            <Field label="端点" className="sm:col-span-2" value={api.base} placeholder="https://api.deepseek.com" onChange={(base) => setApi({ ...api, base })} onBlur={save} />
            <Field label="API Key" type="password" value={api.key} placeholder="sk-…" onChange={(key) => setApi({ ...api, key })} onBlur={save} />
            <Field label="模型" value={api.model} placeholder="deepseek-flash" onChange={(model) => setApi({ ...api, model })} onBlur={save} />
            <div className="flex items-center justify-between gap-3 sm:col-span-2">
              <span className={`min-w-0 truncate text-body ${testMsg ? (testMsg.ok ? 'text-brand-strong' : 'text-danger') : 'text-muted'}`}>
                {testMsg?.text}
              </span>
              <ActionButton disabled={testing} onClick={() => void test()}>
                {testing ? '测试中…' : '测试连通'}
              </ActionButton>
            </div>
          </div>
      )}

      <CloudSection config={config} patch={patch} />

      {config.mode === 'deep' && <AppStyleRulesSection config={config} patch={patch} />}
    </div>
  )
}

/** 云端识别：本地太慢时接手，或者一直用。 */
function CloudSection({ config, patch }: { config: Config; patch: (p: Partial<Config>) => Promise<Config> }) {
  const [key, setKey] = useState(config.cloud_key)
  const [testing, setTesting] = useState(false)
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null)
  useEffect(() => setKey(config.cloud_key), [config.cloud_key])

  const save = () => void patch({ cloud_key: key.trim() })
  const test = async () => {
    save()
    setMsg(null)
    if (!isTauri()) return setMsg({ ok: false, text: '在山谷桌面端里才能测试' })
    setTesting(true)
    try {
      setMsg({ ok: true, text: await invoke<string>('test_cloud_asr', { key: key.trim() }) })
    } catch (e) {
      setMsg({ ok: false, text: String(e) })
    } finally {
      setTesting(false)
    }
  }
  const wait = CLOUD_WAITS.reduce((a, b) =>
    Math.abs(Number(b.value) - config.cloud_after_ms) < Math.abs(Number(a.value) - config.cloud_after_ms) ? b : a,
  ).value

  return (
    <div className="border-t border-line pt-1">
      <Row label="云端识别" help={CLOUD_HELP}>
        {config.cloud_when !== 'off' && !key.trim() && <Tag tone="amber">未填 Key</Tag>}
        <SegmentTrack
          variant="inset"
          ariaLabel="什么时候用云端识别"
          items={CLOUD_MODES}
          value={config.cloud_when}
          onChange={(v) => void patch({ cloud_when: v })}
        />
      </Row>
      {config.cloud_when === 'auto' && (
        <Row label="等多久转云端">
          <SegmentTrack
            variant="inset"
            ariaLabel="等多久转云端"
            items={CLOUD_WAITS}
            value={wait}
            onChange={(v) => void patch({ cloud_after_ms: Number(v) })}
          />
        </Row>
      )}
      {config.cloud_when !== 'off' && (
        <div className="well mt-2 space-y-3.5 px-4 py-4">
          <Field label="千问 API Key" type="password" value={key} placeholder="sk-…" onChange={setKey} onBlur={save} />
          <div className="flex items-center justify-between gap-3">
            <span className={`min-w-0 truncate text-body ${msg ? (msg.ok ? 'text-brand-strong' : 'text-danger') : 'text-muted'}`}>
              {msg ? msg.text : 'qwen-audio-4-asr'}
            </span>
            <ActionButton disabled={testing} onClick={() => void test()}>
              {testing ? '测试中…' : '测试连通'}
            </ActionButton>
          </div>
        </div>
      )}
    </div>
  )
}

const STYLE_OPTIONS = (['agent', 'chat', 'formal', 'faithful', 'general'] as PolishStyle[]).map((v) => ({
  value: v,
  label: POLISH_STYLE_LABEL[v],
}))

function AppStyleRulesSection({ config, patch }: { config: Config; patch: (p: Partial<Config>) => Promise<Config> }) {
  const [draftApps, setDraftApps] = useState<Record<number, string>>({})
  const [draftNames, setDraftNames] = useState<Record<number, string>>({})

  const updateRules = (next: AppStyleRule[]) => void patch({ app_rules: next })

  const commitName = (idx: number) => {
    const val = draftNames[idx]
    if (val === undefined) return
    const trimmed = val.trim() || config.app_rules[idx]?.name || '规则'
    setDraftNames((prev) => {
      const next = { ...prev }
      delete next[idx]
      return next
    })
    if (trimmed !== config.app_rules[idx]?.name) {
      updateRules(config.app_rules.map((r, i) => (i === idx ? { ...r, name: trimmed } : r)))
    }
  }

  const addRule = () => {
    updateRules([
      ...config.app_rules,
      { name: '新应用规则', apps: [], style: 'chat' },
    ])
  }

  const addApps = (index: number) => {
    const raw = (draftApps[index] ?? '').trim()
    if (!raw) return
    const items = raw.split(/[,，、\s]+/).map((s) => s.trim().replace(/\.exe$/i, '')).filter(Boolean)
    if (!items.length) return
    const rules = config.app_rules.map((r, i) => {
      if (i !== index) return r
      const seen = new Set(r.apps.map((a) => a.toLowerCase()))
      const apps = [...r.apps]
      for (const item of items) {
        if (!seen.has(item.toLowerCase())) {
          seen.add(item.toLowerCase())
          apps.push(item)
        }
      }
      return { ...r, apps }
    })
    updateRules(rules)
    setDraftApps((prev) => ({ ...prev, [index]: '' }))
  }

  return (
    <div className="space-y-3 border-t border-line pt-3">
      <Row
        label="按前台应用自动切换风格"
        help="识别松键时刻的前台进程名，自动向云端追加精炼 `<style>` 提示（不改系统提示前缀，保持 DeepSeek 缓存 100% 命中）。"
      >
        <CardSwitch
          ariaLabel="按前台应用自动切换风格"
          checked={config.app_styles_enabled}
          onChange={(v) => void patch({ app_styles_enabled: v })}
        />
      </Row>

      {config.app_styles_enabled && (
        <div className="space-y-2.5">
          {config.app_rules.map((rule, idx) => (
            <div key={idx} className="well space-y-2.5 px-4 py-3">
              <div className="flex flex-wrap items-center gap-2">
                <TextInput
                  size="sm"
                  className="min-w-36 flex-1"
                  aria-label="规则名称"
                  value={draftNames[idx] ?? rule.name}
                  onValueChange={(name) => setDraftNames((prev) => ({ ...prev, [idx]: name }))}
                  onBlur={() => commitName(idx)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') {
                      e.preventDefault()
                      commitName(idx)
                    }
                  }}
                />
                <SelectMenu
                  label="整理风格"
                  value={rule.style}
                  width={180}
                  options={STYLE_OPTIONS}
                  onChange={(style) => {
                    updateRules(config.app_rules.map((r, i) => (i === idx ? { ...r, style: style as PolishStyle } : r)))
                  }}
                />
                <ActionButton
                  iconOnly
                  aria-label={`删除规则 ${rule.name}`}
                  icon={<HugeiconsIcon icon={Delete02Icon} />}
                  onClick={() => updateRules(config.app_rules.filter((_, i) => i !== idx))}
                />
              </div>

              <div className="flex flex-wrap items-center gap-1.5">
                {rule.apps.map((app) => (
                  <span key={app} className="inline-flex h-6 items-center gap-1 rounded-full bg-surface px-2.5 text-meta text-ink-2 ring-1 ring-line">
                    {app}
                    <button
                      type="button"
                      aria-label={`移除 ${app}`}
                      className="inline-flex size-3.5 cursor-pointer items-center justify-center rounded-full text-faint hover:bg-ink/8 hover:text-ink"
                      onClick={() => {
                        updateRules(config.app_rules.map((r, i) => (i === idx ? { ...r, apps: r.apps.filter((a) => a !== app) } : r)))
                      }}
                    >
                      <HugeiconsIcon icon={Cancel01Icon} size={10} />
                    </button>
                  </span>
                ))}
                <div className="flex items-center gap-1.5">
                  <TextInput
                    size="sm"
                    className="w-36"
                    placeholder="进程名如 idea64"
                    value={draftApps[idx] ?? ''}
                    onValueChange={(v) => setDraftApps((prev) => ({ ...prev, [idx]: v }))}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter') {
                        e.preventDefault()
                        addApps(idx)
                      }
                    }}
                  />
                  <ActionButton onClick={() => addApps(idx)}>添加</ActionButton>
                </div>
              </div>
            </div>
          ))}

          <div className="flex justify-end">
            <ActionButton icon={<HugeiconsIcon icon={Add01Icon} />} onClick={addRule}>
              添加规则
            </ActionButton>
          </div>
        </div>
      )}
    </div>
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
  const id = useId()
  return (
    <div className={className}>
      <label htmlFor={id} className="mb-1.5 block text-hint font-medium text-ink-2">{label}</label>
      <TextInput
        id={id}
        type={type}
        clearLabel={`清空${label}`}
        value={value}
        onValueChange={onChange}
        onBlur={onBlur}
        placeholder={placeholder}
      />
    </div>
  )
}

// ------------------------------------------------------------------ 2. 快捷键与悬浮球

function HotkeyBody({ config, patch }: { config: Config; patch: (p: Partial<Config>) => Promise<Config> }) {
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
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-3">
        <SegmentTrack
          variant="inset"
          ariaLabel="触发方式"
          items={TRIGGERS}
          value={config.trigger}
          onChange={(v) => void patch({ trigger: v })}
        />
        {capturing && <Tag tone="amber">按下新组合，松开即完成 · Esc 取消</Tag>}
      </div>

      <div>
        <Row label={config.trigger === 'hold' ? '按住说话' : '开始 / 结束'}>
          <KeyCombo keys={config.talk_keys} waiting={capturing === 'talk'} />
          <ActionButton disabled={capturing !== null} onClick={() => void change('talk')}>
            更改
          </ActionButton>
        </Row>
        <Row label="粘贴上一条">
          <KeyCombo keys={config.paste_keys} waiting={capturing === 'paste'} />
          <ActionButton disabled={capturing !== null} onClick={() => void change('paste')}>
            更改
          </ActionButton>
        </Row>
        <Row
          label="晃动鼠标呼出悬浮球"
          help="快速左右或上下大幅晃动三个来回，球会出现在当前屏幕正中央。点球开始，再点完成，右键取消。球和快捷键录音胶囊都能按住波形拖动。原输入框失去焦点时，拖动结果条左侧可移动，点展开查看全文。"
        >
          <CardSwitch ariaLabel="晃动鼠标呼出悬浮球" checked={config.shake_ball} onChange={(v) => void patch({ shake_ball: v })} />
        </Row>
        <Row label="处理中按 Esc 直接用原话" help="开启后，整理时按 Esc 会直接写入识别原文。">
          <CardSwitch ariaLabel="处理中按 Esc 直接用原话" checked={config.esc_raw} onChange={(v) => void patch({ esc_raw: v })} />
        </Row>
      </div>
      {error && <p className="text-body text-danger">{error}</p>}
    </div>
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

// ------------------------------------------------------------------ 3. 麦克风

interface Device {
  id: string
  rawLabel: string
  name: string
}

function toDevices(list: MediaDeviceInfo[]): Device[] {
  return list
    .filter((d) => d.kind === 'audioinput' && d.deviceId && d.deviceId !== 'default' && d.deviceId !== 'communications')
    .map((d, i) => ({
      id: d.deviceId,
      rawLabel: d.label,
      name: d.label.replace(/\s*\([^()]*(\([^()]*\))?[^()]*\)\s*$/, '') || `输入设备 ${i + 1}`,
    }))
}

type Phase = 'idle' | 'quiet' | 'speak'

function MicBody({ active, config, patch }: { active: boolean; config: Config; patch: (p: Partial<Config>) => Promise<Config> }) {
  const [devices, setDevices] = useState<Device[]>([])
  const [deviceId, setDeviceId] = useStored<string>('deviceId', '')
  const [test, setTest] = useStored<WhisperTest | null>('whisperTest', null)
  const meter = useRef<HTMLDivElement>(null)
  const [hearing, setHearing] = useState<Hearing>('silent')
  const [phase, setPhase] = useState<Phase>('idle')
  const [error, setError] = useState('')
  const stopRef = useRef<(() => void) | null>(null)
  const generation = useRef(0)
  const rec = useRef<{ phase: Phase; quiet: number[]; speak: number[] }>({ phase: 'idle', quiet: [], speak: [] })

  const listenMic = async (id: string, auto = true) => {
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
      if (auto) {
        if (!config.mic) {
          if (id) setDeviceId('')
        } else {
          const want = list.find((d) => d.rawLabel === config.mic)
          if (want && want.id !== id) setDeviceId(want.id)
        }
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
    let timer = 0
    const sync = () => {
      clearTimeout(timer)
      if (active && !document.hidden) {
        timer = window.setTimeout(() => void listenMic(deviceId), 320)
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
  }, [active, deviceId, config.mic])

  const pick = (id: string) => {
    setDeviceId(id)
    const d = devices.find((x) => x.id === id)
    void patch({ mic: d?.rawLabel ?? '' })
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

  const current = config.mic ? devices.find((d) => d.id === deviceId || d.rawLabel === config.mic) : undefined
  const selectedId = config.mic ? (current?.id ?? deviceId) : ''
  const shownMic = config.mic ? (current?.name ?? shortMicName(config.mic)) : '系统默认'
  const v = test && verdict(test)
  const options = [{ value: '', label: '系统默认' }, ...devices.map((d) => ({ value: d.id, label: d.name }))]

  return (
    <div className="space-y-4">
      <div className="flex items-center gap-3">
        <div ref={meter} className="flex h-11 flex-1 items-center gap-[3px]" aria-hidden>{meterBars}</div>
        <HearingDot hearing={hearing} />
      </div>

      <div>
        <Row label="输入设备">
          <SelectMenu
            label="输入设备"
            value={selectedId}
            display={shownMic}
            options={options}
            width={280}
            icon={<HugeiconsIcon icon={Mic01Icon} />}
            onChange={pick}
          />
        </Row>
        <Row
          label="轻声测试"
          help="先安静 2 秒，再用平时的轻声说一句。这里测量说话时的电平与底噪之差。识别效果请用实际听写结果判断。"
        >
          {phase === 'quiet' && <span className="text-body text-ink">保持安静…</span>}
          {phase === 'speak' && <span className="text-body text-ink">现在轻声说一句…</span>}
          {phase === 'idle' && v && <Tag tone={v.tone}>{v.label}</Tag>}
          <ActionButton disabled={phase !== 'idle'} onClick={() => void runTest()}>
            {test ? '再测一次' : '开始'}
          </ActionButton>
        </Row>
      </div>

      {test && phase === 'idle' && (
        <div className="grid grid-cols-3 gap-3">
          <Stat label="底噪" value={`${test.floor.toFixed(0)} dB`} />
          <Stat label="轻声" value={`${test.speech.toFixed(0)} dB`} />
          <Stat label="高出" value={`${(test.speech - test.floor).toFixed(0)} dB`} tone="brand" />
        </div>
      )}
      {error && <p className="text-body text-danger">{error}</p>}
    </div>
  )
}

function HearingDot({ hearing }: { hearing: Hearing }) {
  const color = hearing === 'normal' ? 'bg-brand' : hearing === 'faint' ? 'bg-sun' : 'bg-faint/50'
  return (
    <span className="flex shrink-0 items-center gap-2 text-hint text-muted">
      <span className={`size-2 rounded-full transition-colors duration-300 ${color}`} />
      <span className="w-12 text-right">{HEARING_LABEL[hearing]}</span>
    </span>
  )
}

const meterBars = Array.from({ length: 64 }, (_, i) => {
  const at = (i + 0.5) / 64
  return (
    <span
      key={i}
      className="meter-bar h-full flex-1 origin-center rounded-full"
      style={{
        '--height': (0.3 + 0.7 * Math.sin((at * Math.PI) / 2)).toFixed(3),
        '--mix': Math.round(at ** 1.6 * 100) + '%',
      } as React.CSSProperties}
    />
  )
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

// ------------------------------------------------------------------ 4. 胶囊预览（假桌面 + Liquid Glass 六态切换）

function CapsulePreviewBody() {
  const [state, setState] = useState<Preview>('recording')
  const v = CAPSULE_VIEW[state]
  return (
    <div data-theme="light" className={`relative min-h-[390px] overflow-hidden rounded-[22px] ${DESK}`}>
      {/* 顶部悬浮 Alight Liquid Glass 6 态切换条 */}
      <div className="relative z-20 flex justify-center px-4 pt-4">
        <SegmentTrack
          variant="glass"
          compact
          ariaLabel="胶囊状态"
          items={CAPSULE_STATES}
          value={state}
          onChange={setState}
        />
      </div>

      <div className="absolute top-[74px] left-6 w-[52%] rounded-2xl bg-white/95 p-4 text-body text-neutral-700 shadow-xl">
        <div className="mb-2.5 flex gap-1.5">
          <span className="size-2.5 rounded-full bg-rose-300" />
          <span className="size-2.5 rounded-full bg-amber-300" />
          <span className="size-2.5 rounded-full bg-emerald-300" />
        </div>
        <p className="font-medium text-neutral-900">给 CI 的说明</p>
        <p className="mt-1 text-neutral-500">{state === 'error' ? '焦点已经切走' : '|'}</p>
      </div>
      <div className="absolute top-[86px] right-6 w-48 rounded-2xl bg-neutral-900/85 p-3.5 font-mono text-[13px] leading-6 text-neutral-100 shadow-xl">
        $ gh run list
        <br />✓ build · main
        <br />✓ test · main
        <br />● deploy · queued
      </div>
      <div className="absolute inset-x-0 bottom-5 z-20 flex justify-center">
        <CapsuleView state={v.state} text={v.text} note={v.note} preview />
      </div>
    </div>
  )
}

const TYPELESS_MODES: SegmentItem<TypelessMode>[] = [
  { value: 'off', label: '仅用山谷' },
  { value: 'shadow', label: '隐藏跟录' },
  { value: 'both', label: '同时显示' },
]

const AUDIO_MODES: SegmentItem<'off' | 'last'>[] = [
  { value: 'off', label: '不保存' },
  { value: 'last', label: '仅留最近一条' },
]

// ------------------------------------------------------------------ 5. 系统与关于

function formatSyncTime(ms: number): string {
  if (!ms) return '尚未同步'
  const d = new Date(ms)
  const now = new Date()
  const sameDay = d.getFullYear() === now.getFullYear() && d.getMonth() === now.getMonth() && d.getDate() === now.getDate()
  return sameDay
    ? d.toLocaleTimeString('zh-CN', { hour12: false, hour: '2-digit', minute: '2-digit', second: '2-digit' })
    : d.toLocaleString('zh-CN', { hour12: false, month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })
}

interface LanState { paired: boolean; last: number; listening: boolean }

function PhoneLink() {
  const [state, setState] = useState<LanState>()
  const [qr, setQr] = useState('')
  const [confirm, setConfirm] = useState(false)

  useEffect(() => {
    if (!isTauri()) return
    void invoke<LanState>('lan_status').then(setState).catch(() => {})
    const off = listen<LanState>('lan-state', ({ payload }) => {
      setState(payload)
      setQr('')
      setConfirm(false)
    })
    return () => { void off.then(f => f()) }
  }, [])

  useEffect(() => {
    if (!qr) return
    const timer = window.setTimeout(() => setQr(''), 180000)
    return () => {
      window.clearTimeout(timer)
      void invoke('lan_cancel').catch(() => {})
    }
  }, [qr])

  const pair = async () => {
    if (qr) { setQr(''); return }
    try {
      setQr(await invoke<string>('lan_pair'))
    } catch (e) { toast(String(e)) }
  }

  const forget = async () => {
    if (!confirm) { setConfirm(true); return }
    try {
      await invoke('lan_forget')
      setState(await invoke<LanState>('lan_status'))
      setConfirm(false)
    } catch (e) { toast(String(e)) }
  }

  return (
    <>
      <Row label="手机直连" help="手机扫码配对后，在同一局域网下自动双向同步历史和词典，两边的剪贴板也互通；出门后手机本地暂存，回家连上 Wi-Fi 自动发现电脑并补传。一次配对一台手机，重新配对会替换旧手机。">
        {state?.paired && !qr && (
          <ActionButton size="sm" onClick={() => void forget()}>{confirm ? '确认解除' : '解除配对'}</ActionButton>
        )}
        <ActionButton size="sm" onClick={() => { setConfirm(false); void pair() }}>
          {qr ? '取消配对' : state?.paired ? '重新配对' : '显示配对码'}
        </ActionButton>
      </Row>
      {qr ? (
        <div className="well my-2.5 flex flex-col items-center gap-2 px-4 py-4 text-body text-ink">
          <img width={228} height={228} src={qr} alt="山谷手机配对二维码" />
          <span>打开手机山谷，在设置里点「扫码配对」</span>
          <span className="text-hint text-muted">同一局域网可用，3 分钟后失效</span>
        </div>
      ) : state?.paired && (
        <div className="text-hint text-muted py-2">
          {state.last ? `上次直连 ${formatSyncTime(state.last)}` : '手机已配对，等待连接'}
        </div>
      )}
    </>
  )
}

const KEEP_HOURS: SegmentItem<string>[] = [
  { value: '12', label: '半天' },
  { value: '24', label: '一天' },
  { value: '168', label: '七天' },
  { value: '0', label: '不删' },
]

function SystemBody({
  config,
  patch,
  info,
  diag,
  onDiagChange,
}: {
  config: Config
  patch: (p: Partial<Config>) => Promise<Config>
  info: AppInfo | null
  diag: boolean
  onDiagChange: (next: boolean, updatedInfo?: AppInfo) => void
}) {
  const pickAudio = async (v: 'off' | 'last') => {
    const enabled = v === 'last'
    onDiagChange(enabled)
    if (!isTauri()) return
    try {
      const actual = await invoke<boolean>('set_diagnostic', { enabled })
      onDiagChange(actual, info ? { ...info, diag: actual } : undefined)
    } catch (e) {
      onDiagChange(!enabled)
      toast(String(e))
    }
  }

  const pickInbox = async () => {
    try {
      const dir = await invoke<string | null>('pick_folder')
      if (dir) await patch({ inbox_dir: dir })
    } catch (e) { toast(String(e)) }
  }

  const typelessHelp = info && !info.typeless_installed
    ? `${TYPELESS_HELP_BASE}\n\n当前未检测到本机 Typeless，使用「仅用山谷」即可；安装后可直接切换协同模式。`
    : TYPELESS_HELP_BASE

  return (
    <div>
      <Row label="版本">
        <span className="text-body text-ink-2 tabular-nums">
          {info ? info.version : '0.1.0-preview.3'}
        </span>
      </Row>
      <Row label="开机自启动" help="登录 Windows 后山谷自动在托盘里启动，不弹窗口。">
        <CardSwitch ariaLabel="开机自启动" checked={config.autostart} onChange={(v) => void patch({ autostart: v })} />
      </Row>
      <PhoneLink />
      <Row label="Typeless 协同" help={typelessHelp}>
        <SegmentTrack
          variant="inset"
          compact
          ariaLabel="Typeless 协同"
          items={TYPELESS_MODES}
          value={config.typeless_mode}
          onChange={(v) => void patch({ typeless_mode: v })}
        />
      </Row>
      <Row label="手动改词自动记住" help="粘贴上屏后 60 秒内修改错词，胶囊会弹出「已将 X 改为 Y」并附「撤销」按钮，一键即可撤回，无需进词典操作。拿不准的改动先不提示，30 天内再改一次才生效。">
        <CardSwitch ariaLabel="手动改词自动记住" checked={config.learn} onChange={(v) => void patch({ learn: v })} />
      </Row>
      <Row label="保存听写历史" help="只保存文字与诊断现场，不占音频空间。关闭后保留已有记录，也不再上传新记录。">
        <CardSwitch ariaLabel="保存听写历史" checked={config.keep_history} onChange={(v) => void patch({ keep_history: v })} />
      </Row>
      <Row label="剪贴板历史" help="记下复制过的文字和图片，在「历史 → 剪贴板」里查看。密码管理器标了「别记」的不记。关闭后已有记录还在。">
        <CardSwitch ariaLabel="剪贴板历史" checked={config.clip_history} onChange={(v) => void patch({ clip_history: v })} />
      </Row>
      {config.clip_history && (
        <Row label="和手机互通剪贴板" help="配对的手机在同一 Wi-Fi 下时，两边复制的文字和图片互相能粘贴。只走局域网加密直连，不经过任何服务器。">
          <CardSwitch ariaLabel="和手机互通剪贴板" checked={config.clip_sync} onChange={(v) => void patch({ clip_sync: v })} />
        </Row>
      )}
      <Row label="手机发来的文件" help="在手机相册里选好图，点分享，选「发到电脑」，电脑就会收下并放进剪贴板，直接粘贴。默认存在「下载 → Valley」，可以换成别的文件夹。">
        <span className="max-w-72 truncate text-body text-ink-2" title={config.inbox_dir || undefined}>{config.inbox_dir || '下载 → Valley'}</span>
        <ActionButton size="sm" onClick={() => void pickInbox()}>换文件夹</ActionButton>
      </Row>
      <Row label="收到后多久自动删" help="到时间直接删掉，不进回收站。想长期留的，把文件挪到别的文件夹就不会被删。">
        <SegmentTrack
          variant="inset"
          compact
          ariaLabel="收到后多久自动删"
          items={KEEP_HOURS}
          value={String(config.inbox_hours)}
          onChange={(v) => void patch({ inbox_hours: Number(v) })}
        />
      </Row>
      <Row label="显示手机通知" help="手机上弹的通知同时在电脑上弹一条，不保存。还要在手机山谷的设置里打开「手机通知显示到电脑」。">
        <CardSwitch ariaLabel="显示手机通知" checked={config.phone_notes} onChange={(v) => void patch({ phone_notes: v })} />
      </Row>
      <Row label="录音" help={AUDIO_HELP}>
        <SegmentTrack
          variant="inset"
          compact
          ariaLabel="录音留存"
          items={AUDIO_MODES}
          value={diag ? 'last' : 'off'}
          onChange={(v) => void pickAudio(v)}
        />
      </Row>
      <Row label="数据与联网" help={DATA_HELP}>
        <span className="text-body text-ink-2">本机 · 仅整理联网</span>
      </Row>
    </div>
  )
}
