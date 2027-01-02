// 剪贴板历史：电脑和手机上复制过的文字、图片都在这里，点一下就放回剪贴板。
import { useCallback, useEffect, useMemo, useRef, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon, Delete02Icon, PinIcon, PinOffIcon, Search01Icon } from '@hugeicons/core-free-icons'
import { toast } from '@/components/Toast'
import { isTauri } from '@/lib/config'
import { ActionButton, Empty, Help, Tag, TextInput } from './ui'

interface Clip {
  id: string
  kind: 'text' | 'image'
  text: string
  chars: number
  w: number
  h: number
  at: number
  mine: boolean
  pinned: boolean
}

const BATCH = 60

const HELP = `#### 两端互通
手机配对后，在同一 Wi-Fi 下：手机上复制的，电脑直接 Ctrl+V；电脑上复制的，手机弹出山谷键盘就能粘贴。文字和图片都行。

#### 留多久
最近 200 条、30 天；固定的一直留着。删掉一条，另一端也会删。

#### 不记什么
密码管理器标了「别记」的内容、山谷和 Typeless 出字时经过剪贴板的文字都不记。单段超过 20 万字节的文字、超过 16 MB 的图片也不记。

历史以明文存在本机数据目录，可以在「设置 → 系统与关于」里关掉。`

function when(at: number) {
  const d = new Date(at)
  const t = d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
  return d.toDateString() === new Date().toDateString() ? t : `${d.getMonth() + 1}月${d.getDate()}日 ${t}`
}

/** 图片按编号取一次，滚出去就释放。 */
function Picture({ clip }: { clip: Clip }) {
  const [url, setUrl] = useState('')
  useEffect(() => {
    let dead = false
    let made = ''
    void invoke<ArrayBuffer>('clip_image', { id: clip.id })
      .then((b) => {
        if (dead) return
        made = URL.createObjectURL(new Blob([b]))
        setUrl(made)
      })
      .catch(() => {})
    return () => {
      dead = true
      if (made) URL.revokeObjectURL(made)
    }
  }, [clip.id])
  return (
    <div className="well flex h-40 items-center justify-center overflow-hidden">
      {url && <img src={url} alt={`图片 ${clip.w}×${clip.h}`} className="max-h-full max-w-full object-contain" draggable={false} />}
    </div>
  )
}

export function Clips({ live, tabs }: { live: boolean; tabs: ReactNode }) {
  const [items, setItems] = useState<Clip[]>([])
  const [more, setMore] = useState(false)
  const [query, setQuery] = useState('')
  const [error, setError] = useState('')
  const [loaded, setLoaded] = useState(false)
  const [sure, setSure] = useState(false)
  const [rev, setRev] = useState(0)
  const size = useRef(BATCH)

  useEffect(() => {
    if (!isTauri()) return
    const off = listen('clips-changed', () => setRev((n) => n + 1))
    return () => { void off.then((f) => f()) }
  }, [])

  const load = useCallback(async () => {
    if (!isTauri()) { setError('请在山谷桌面端查看剪贴板历史'); return }
    try {
      const got = await invoke<Clip[]>('clip_list', { query, offset: 0, limit: size.current })
      setItems(got)
      setMore(got.length === size.current)
      setError('')
    } catch (e) { setError(String(e)) }
    setLoaded(true)
  }, [query])

  useEffect(() => {
    if (!live) return
    const t = setTimeout(() => void load(), query ? 160 : 0)
    return () => clearTimeout(t)
  }, [live, load, query, rev])

  const act = async (run: () => Promise<unknown>, done = '') => {
    try {
      await run()
      if (done) toast(done)
    } catch (e) { toast(String(e)) }
  }

  const [pinned, rest] = useMemo(() => [items.filter((c) => c.pinned), items.filter((c) => !c.pinned)], [items])

  const card = (c: Clip) => (
    <article key={c.id} className="item-card flex flex-col gap-2.5 px-4 py-3.5">
      <button
        type="button"
        className="min-w-0 flex-1 cursor-pointer text-left"
        aria-label="复制这一条"
        onClick={() => void act(() => invoke('clip_copy', { id: c.id }), '已复制，可以直接粘贴')}
      >
        {c.kind === 'image'
          ? <Picture clip={c} />
          : <p className="line-clamp-6 text-body break-words whitespace-pre-wrap text-ink">{c.text.trim()}</p>}
      </button>
      <footer className="flex items-center gap-2 text-meta text-muted tabular-nums">
        <span>{c.mine ? '电脑' : '手机'} · {when(c.at)}{c.kind === 'image' ? ` · ${c.w}×${c.h}` : c.chars > 200 ? ` · ${c.chars.toLocaleString()} 字` : ''}</span>
        <span className="ml-auto flex items-center gap-1">
          <ActionButton iconOnly tone="quiet" aria-label="复制" title="复制" icon={<HugeiconsIcon icon={Copy01Icon} />}
            onClick={() => void act(() => invoke('clip_copy', { id: c.id }), '已复制，可以直接粘贴')} />
          <ActionButton iconOnly tone="quiet" aria-label={c.pinned ? '取消固定' : '固定'} title={c.pinned ? '取消固定' : '固定'}
            icon={<HugeiconsIcon icon={c.pinned ? PinOffIcon : PinIcon} />}
            onClick={() => void act(() => invoke('clip_pin', { id: c.id, on: !c.pinned }))} />
          <ActionButton iconOnly tone="quiet" aria-label="删除" title="删除" icon={<HugeiconsIcon icon={Delete02Icon} />}
            onClick={() => void act(() => invoke('clip_delete', { id: c.id }))} />
        </span>
      </footer>
    </article>
  )

  const grid = (list: Clip[]) => <div className="grid grid-cols-1 items-start gap-2.5 md:grid-cols-2 xl:grid-cols-3">{list.map(card)}</div>

  return (
    <div className="bento-stage flex flex-col gap-4">
      <header className="flex flex-wrap items-center gap-2.5 px-1">
        {tabs}
        <Help title="剪贴板">{HELP}</Help>
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <TextInput className="w-56" size="sm" start={<HugeiconsIcon icon={Search01Icon} />} aria-label="搜索剪贴板" placeholder="搜索文字" value={query} onValueChange={setQuery} />
          {rest.length > 0 && (
            <ActionButton
              icon={<HugeiconsIcon icon={Delete02Icon} />}
              onBlur={() => setSure(false)}
              onClick={() => {
                if (!sure) { setSure(true); return }
                setSure(false)
                void act(() => invoke('clip_clear'), '已清空，固定的还在')
              }}
            >
              {sure ? '确定清空' : '清空'}
            </ActionButton>
          )}
        </div>
      </header>

      {error && <div role="alert" className="card px-5 py-3 text-hint text-danger">{error}</div>}
      {!error && loaded && !items.length && (
        <div className="card px-6 py-10"><Empty>{query ? '没有匹配的内容' : '复制过的文字和图片会出现在这里'}</Empty></div>
      )}
      {pinned.length > 0 && (
        <section className="space-y-2.5">
          <div className="px-1.5"><Tag tone="green">已固定</Tag></div>
          {grid(pinned)}
        </section>
      )}
      {rest.length > 0 && grid(rest)}
      {more && (
        <div className="flex justify-center py-2">
          <ActionButton tone="quiet" onClick={() => { size.current += BATCH; void load() }}>继续加载</ActionButton>
        </div>
      )}
    </div>
  )
}
