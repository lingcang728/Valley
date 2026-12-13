import { useEffect, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { isTauri } from '@/lib/config'
import catalog from '../../../scripts/models.json'
import { Card, CardButton, Help, Tag } from './ui'

type Id = keyof typeof catalog
type Source = 'huggingface' | 'modelscope'
interface Status {
  weight: 'missing' | 'invalid' | 'different' | 'installed'
  path: string
  target: string
  managed: boolean
  blocked: boolean
  missingEngine: string[]
  job: { active: boolean; cancelling: boolean; received: number; source: Source | null; error: string | null }
}

const sourceLabel = { huggingface: 'Hugging Face', modelscope: '魔搭' }
const gb = (bytes: number) => (bytes / 1_000_000_000).toFixed(2) + ' GB'

// The native job survives closing the settings window. Poll only while a download is
// active; late replies from an old check must never undo a newer action.
function useModel(id: Id) {
  const [status, setStatus] = useState<Status>()
  const [error, setError] = useState('')
  const [busy, setBusy] = useState(false)
  const [request, refresh] = useState({ force: false })

  useEffect(() => {
    if (!isTauri()) return
    let live = true
    let timer: ReturnType<typeof setTimeout>
    async function read(force: boolean) {
      try {
        const next = await invoke<Status>('model_status', { id, force })
        if (!live) return
        setStatus(next)
        setError('')
        if (next.job.active) timer = setTimeout(() => { void read(false) }, 400)
      } catch (e) {
        if (live) setError(String(e))
      } finally {
        if (live) setBusy(false)
      }
    }
    void read(request.force)
    return () => { live = false; clearTimeout(timer) }
  }, [id, request])

  function check() {
    setBusy(true)
    refresh({ force: true })
  }

  async function act(source?: Source) {
    setBusy(true)
    try {
      if (source) await invoke('download_model', { id, source })
      else await invoke('cancel_model_download', { id })
      refresh({ force: false })
    } catch (e) {
      setError(String(e))
      setBusy(false)
    }
  }

  return { id, status, error, busy, check, act }
}

function ModelRow({ id, status, error, busy, act }: ReturnType<typeof useModel>) {
  const spec = catalog[id]
  const job = status?.job
  const verified = status?.weight === 'installed'
  const ready = verified || status?.weight === 'different'
  const state = !isTauri() ? '桌面端可用' : busy || (!status && !error) ? '检查中'
    : error ? '检查失败' : job?.active ? (job.cancelling ? '取消中' : '下载中')
    : verified ? '已安装' : status?.blocked || status?.weight === 'invalid' ? '文件异常'
    : status?.weight === 'different' ? '已安装 · 本地版' : '待下载'
  return (
    <section className="space-y-2 border-b border-line py-4 first:pt-0 last:border-0" aria-label={spec.name}>
      <div className="flex flex-wrap items-center gap-2">
        <h3 className="text-label">{spec.name}</h3>
        <Help title={spec.name}>
          <p>{spec.quantizer} 量化 · {spec.quant} · Apache-2.0</p>
          <p className="break-all select-text">{spec.url.split('/').pop()}</p>
          <p className="break-all select-text">SHA-256：{spec.sha}</p>
          {status && <>
            <p className="break-all select-text">当前查找位置：{status.path}</p>
            {!status.managed && status.target && <p className="break-all select-text">推荐版下载到：{status.target}</p>}
            {!!status.missingEngine.length && <p className="break-all select-text">缺少：{status.missingEngine.join('、')}</p>}
          </>}
          <p className="break-all select-text">国际下载地址：{spec.url}</p>
          {spec.modelscope && <p className="break-all select-text">国内下载地址：{spec.modelscope}</p>}
        </Help>
        <span className="ml-auto" role="status">
          <Tag tone={error || status?.blocked ? 'amber' : ready ? 'green' : 'neutral'}>{state}</Tag>
        </span>
      </div>
      <p className="text-hint text-muted">{id === 'asr' ? '听写必需' : '自然整理、选区改写 · 可选'} · {gb(spec.bytes)}</p>
      {status && !job?.active && !error && <>
        {verified && <p className="text-hint text-brand-strong">SHA-256 已核对 · {status.managed ? '本机模型目录' : '已有运行库'}</p>}
        {status.weight === 'different' && <p className="text-hint text-brand-strong">已检测到运行库中的本地模型，可离线使用（校验值与推荐版不同，下载推荐版不会覆盖原文件）。</p>}
        {status.weight === 'invalid' && <p className="text-hint text-danger">运行库中的文件大小或类型不符，原件已保留。</p>}
        {status.blocked && <p className="text-hint text-danger">下载目录的同名文件未通过校验。请按问号中的路径移走该文件，再重新检查。</p>}
        {!ready && !status.blocked && <div className="flex flex-wrap items-center gap-2">
          {spec.modelscope && <CardButton disabled={busy} aria-label={`从魔搭下载 ${spec.name}`} onClick={() => act('modelscope')}>下载 · 魔搭</CardButton>}
          <CardButton disabled={busy} aria-label={`从 Hugging Face 下载 ${spec.name}`} onClick={() => act('huggingface')}>下载 · Hugging Face</CardButton>
          {!spec.modelscope && <span className="text-meta text-muted">魔搭暂未核实同版</span>}
        </div>}
        {status.weight === 'different' && !status.blocked && <details className="text-meta text-muted">
          <summary className="cursor-pointer select-none">可选：下载校验一致的推荐版本</summary>
          <div className="mt-2 flex flex-wrap items-center gap-2">
            {spec.modelscope && <CardButton disabled={busy} aria-label={`从魔搭下载 ${spec.name}`} onClick={() => act('modelscope')}>下载 · 魔搭</CardButton>}
            <CardButton disabled={busy} aria-label={`从 Hugging Face 下载 ${spec.name}`} onClick={() => act('huggingface')}>下载 · Hugging Face</CardButton>
            {!spec.modelscope && <span className="text-meta text-muted">魔搭暂未核实同版</span>}
          </div>
        </details>}
        {verified && status.managed && job?.source && <p className="text-meta text-muted">下次加载时生效，已运行的旧版可重启山谷切换。</p>}
      </>}
      {job?.active && <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1 text-meta text-ink-2 tabular-nums">
          {job.source && sourceLabel[job.source]} · {job.received === spec.bytes ? '校验中' : `${Math.floor(job.received * 100 / spec.bytes)}% · ${gb(job.received)}`}
          <progress className="block h-2 w-full accent-brand" aria-label={`${spec.name} 下载进度`} value={job.received} max={spec.bytes} />
        </div>
        <CardButton disabled={job.cancelling || busy} onClick={() => act()}>取消</CardButton>
      </div>}
      {error && <p role="alert" className="text-hint text-danger">{error}</p>}
      {!verified && !error && job?.error && <p role="status" className="text-hint text-ink-2">{job.error}</p>}
    </section>
  )
}

export function ModelsCard() {
  const asr = useModel('asr')
  const polish = useModel('polish')
  const missingAsr = !!asr.status?.missingEngine.length
  const missingPolish = !!polish.status?.missingEngine.length
  const busy = [asr, polish].some(m => m.busy || (m.status?.job.active && !m.error))
  return (
    <Card title="本地模型"
      help="下载前可在各模型的问号中查看文件、校验值和路径。只下载选定的模型，不会自动换源、更新运行库或发送你的录音。校验成功后，推荐版优先于运行库里的同名文件。"
      aside={<CardButton disabled={busy || !isTauri()} onClick={() => { asr.check(); polish.check() }}>重新检查</CardButton>}>
      <ModelRow {...asr} />
      <ModelRow {...polish} />
      {(missingAsr || missingPolish) && <details className="well mt-1 px-4 py-3 text-hint text-ink-2">
        <summary className="cursor-pointer font-medium">
          缺少{missingAsr && missingPolish ? '识别和整理' : missingAsr ? '识别' : '整理'}引擎 · 查看准备步骤
        </summary>
        <p className="mt-2">模型不含运行库。在山谷源码根目录打开 PowerShell，运行：</p>
        <code className="mt-1 block break-words select-all">node scripts/runtime.mjs --download --engines-only{!missingAsr && ' --polish'}</code>
        {missingAsr && missingPolish && <p>需要整理或改写时，在命令末尾加 <code className="select-text">--polish</code>。</p>}
        <p className="mt-2">将生成的 runtime 文件夹放在 valley.exe 旁，重启后重新检查。若已设置 VALLEY_ASSETS，请放到指定目录。也可按源码中的 docs/runtime.md 手动准备。</p>
      </details>}
      {!missingAsr && !missingPolish && <p className="mt-auto pt-2 text-meta text-muted">{!isTauri() ? '请在山谷桌面端检查和下载模型。' : '下载并校验后即可离线使用。这里只检查关键引擎文件，不检测显卡和驱动。'}</p>}
    </Card>
  )
}
