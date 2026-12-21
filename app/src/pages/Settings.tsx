import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon } from '@hugeicons/core-free-icons'
import { CapsuleView, type CapsuleState } from '@/capsule/CapsuleView'
import {
  GlassMenu,
  GlassMenuContent,
  GlassMenuGroup,
  GlassMenuRadioGroup,
  GlassMenuRadioItem,
  GlassMenuTrigger,
} from '@/components/liquid-glass/glass-menu'
import { toast } from '@/components/liquid-glass/glass-toast'
import { isTauri, useConfig, type TypelessMode } from '@/lib/config'
import { usePopup } from '@/lib/popup'
import { ModelRow } from './ModelsCard'
import { SyncDevicesCard } from './SyncDevicesCard'
import { Card, CardSwitch, CardTabs, Row } from './ui'

interface AppInfo {
  version: string
  rev: string
  diag: boolean
  typeless_installed: boolean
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

const TYPELESS_LABELS: Record<TypelessMode, string> = {
  off: '仅用山谷',
  shadow: '隐藏跟录',
  both: '同时显示',
}

const TYPELESS_HELP_BASE = `#### 仅用山谷
独立使用山谷，不与 Typeless 共用说话键、不干预它的界面与粘贴，也不自动后台同步历史。

#### 隐藏跟录
与 Typeless 共用说话键与触发方式。山谷自动隐藏 Typeless 录音条（改在胶囊左侧显示小圆点）并拦下它晚到的重复粘贴，只让山谷上屏，后台自动同步记录供「双录对照」。

#### 同时显示
与 Typeless 共用说话键，**不隐藏**对方录音条、**不拦截**对方粘贴，方便并排双窗演示或同时查看两边结果（在普通单一输入框里两边都会写入）。`

const AUDIO_HELP = `山谷历史库只存文字与诊断统计，不存音频。

- **不保存**：识别完成后立即丢弃原音，最省空间也最隐私。
- **仅留最近一条**：在本地日志目录覆盖保留最近一次录音（\`diag-last.wav\`，超过 3 分钟不留）和按键诊断，方便排查识别问题。`

const MODEL_HELP = `Cohere Transcribe 2.0 混合量化模型（约 1.64 GB），需支持 CUDA 12 的 NVIDIA 显卡。首次使用点「下载」自动安装运行库与模型，就绪后显示绿色勾勾。`

const DATA_HELP = `配置、词典与历史均存在 \`%APPDATA%\\local.valley.voice\`（API Key 明文保存在本机 \`config.json\`）。

「忠实听写」全程不联网；仅在「整理」模式调用 DeepSeek API、测试连通或首次下载模型时联网，不上传麦克风录音。`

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
        <article className="settings-card settings-card-wide">
          <SyncDevicesCard />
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
  const [diag, setDiag] = useState(false)
  const typelessMenu = usePopup()
  const audioMenu = usePopup()

  useEffect(() => {
    if (!isTauri()) return
    void invoke<AppInfo>('get_app_info')
      .then((res) => {
        setInfo(res)
        setDiag(res.diag)
      })
      .catch(() => {})
  }, [])

  const pickAudio = async (v: string) => {
    const enabled = v === 'last'
    setDiag(enabled)
    if (!isTauri()) return
    try {
      const actual = await invoke<boolean>('set_diagnostic', { enabled })
      setDiag(actual)
      setInfo((prev) => (prev ? { ...prev, diag: actual } : prev))
    } catch (e) {
      setDiag(!enabled)
      toast(String(e))
    }
  }

  const typelessHelp = info && !info.typeless_installed
    ? `${TYPELESS_HELP_BASE}\n\n当前未检测到本机 Typeless，使用「仅用山谷」即可；安装后可直接切换协同模式。`
    : TYPELESS_HELP_BASE

  return (
    <Card title="关于">
      <Row label="版本">
        <span className="text-body text-ink-2 tabular-nums">
          {info ? info.version : '0.1.0-preview.2'}
        </span>
      </Row>
      <Row label="开机自启动" help="登录 Windows 后山谷自动在托盘里启动，不弹窗口。">
        <CardSwitch checked={cfg.autostart} onChange={v => void patch({ autostart: v })} />
      </Row>
      <Row label="Typeless 协同" help={typelessHelp}>
        <GlassMenu {...typelessMenu}>
          <GlassMenuTrigger className="glass-fallback">
            <span>{TYPELESS_LABELS[cfg.typeless_mode]}</span>
            <HugeiconsIcon icon={ArrowDown01Icon} />
          </GlassMenuTrigger>
          <GlassMenuContent side="bottom" align="end" className="min-w-52">
            <GlassMenuGroup>
              <GlassMenuRadioGroup
                value={cfg.typeless_mode}
                onValueChange={(v) => void patch({ typeless_mode: v as TypelessMode })}
              >
                <GlassMenuRadioItem value="off">仅用山谷</GlassMenuRadioItem>
                <GlassMenuRadioItem value="shadow">隐藏跟录（只让山谷上屏）</GlassMenuRadioItem>
                <GlassMenuRadioItem value="both">同时显示（两个一起）</GlassMenuRadioItem>
              </GlassMenuRadioGroup>
            </GlassMenuGroup>
          </GlassMenuContent>
        </GlassMenu>
      </Row>
      <ModelRow label="识别模型" help={MODEL_HELP} />
      <Row label="整理" help="「整理」模式调用 DeepSeek API（默认 deepseek-flash），仅发送听写文本、相关候选词和前台窗口文字，不上传录音。">
        <span className="text-body text-ink-2">DeepSeek API</span>
      </Row>
      <Row label="录音" help={AUDIO_HELP}>
        <GlassMenu {...audioMenu}>
          <GlassMenuTrigger className="glass-fallback">
            <span>{diag ? '仅留最近一条' : '不保存'}</span>
            <HugeiconsIcon icon={ArrowDown01Icon} />
          </GlassMenuTrigger>
          <GlassMenuContent side="bottom" align="end" className="min-w-52">
            <GlassMenuGroup>
              <GlassMenuRadioGroup value={diag ? 'last' : 'off'} onValueChange={(v) => void pickAudio(v)}>
                <GlassMenuRadioItem value="off">不保存（识别完即丢）</GlassMenuRadioItem>
                <GlassMenuRadioItem value="last">仅留最近一条（排障用）</GlassMenuRadioItem>
              </GlassMenuRadioGroup>
            </GlassMenuGroup>
          </GlassMenuContent>
        </GlassMenu>
      </Row>
      <Row label="数据与联网" help={DATA_HELP}>
        <span className="text-body text-ink-2">本机 · 仅整理联网</span>
      </Row>
    </Card>
  )
}
