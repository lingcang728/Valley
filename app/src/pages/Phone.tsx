// 和手机来往的文件：手机分享来的一批批文件，以及在电脑上翻手机相册。
import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { SegmentTrack, type SegmentItem } from '@alightjs/react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Copy01Icon, Delete02Icon, File01Icon, Folder01Icon, Link01Icon, SentIcon, Tick02Icon } from '@hugeicons/core-free-icons'
import { toast } from '@/components/Toast'
import { isTauri } from '@/lib/config'
import { ActionButton, Empty, Help, Tag, useStored } from './ui'

interface Batch {
  id: string
  at: number
  until: number
  dir: string
  files: { name: string; bytes: number; image: boolean }[]
}
interface Photo {
  id: number
  name: string
  at: number
  w: number
  h: number
}
type Side = 'inbox' | 'photos'

const SIDES: SegmentItem<Side>[] = [
  { value: 'inbox', label: '收到的' },
  { value: 'photos', label: '手机相册' },
]
const ALBUMS: SegmentItem<'all' | 'shots'>[] = [
  { value: 'all', label: '全部' },
  { value: 'shots', label: '截图' },
]
const PAGE = 60
const FACES = 6

const HELP = `#### 手机发到电脑
在手机相册里选好图，点分享，选「发到电脑」。一次最多 200 个，不用给相册权限。电脑收下后整批放进剪贴板，直接 Ctrl+V。不在家时先存在手机里，回到家里 Wi-Fi 自动补发。

#### 截图
手机山谷的设置里打开「截图自动到电脑剪贴板」，截完图电脑上就能粘贴。

#### 电脑发到手机
点「发到手机」选文件，或者把文件拖进这一页。图片进手机相册，其余进「下载」，都在 Valley 文件夹里。

#### 多久删掉
默认半天后自动删，可以在「设置 → 系统与关于」里改。从相册里「存到文件夹」的不会删。

全程只走局域网加密直连，不经过任何服务器。`

const when = (at: number) => {
  const d = new Date(at)
  const t = d.toLocaleTimeString('zh-CN', { hour: '2-digit', minute: '2-digit', hour12: false })
  return d.toDateString() === new Date().toDateString() ? t : `${d.getMonth() + 1}月${d.getDate()}日 ${t}`
}
const size = (n: number) => (n < 1 << 20 ? `${Math.max(1, Math.round(n / 1024))} KB` : `${(n / (1 << 20)).toFixed(1)} MB`)
const left = (until: number) => {
  if (!until) return ''
  const h = (until - Date.now()) / 3_600_000
  return h < 1 ? ' · 不到 1 小时后删' : h < 48 ? ` · ${Math.round(h)} 小时后删` : ` · ${Math.round(h / 24)} 天后删`
}

/** 滚到附近才取图，离开页面就释放。 */
function Lazy({ load, alt }: { load: () => Promise<ArrayBuffer>; alt: string }) {
  const box = useRef<HTMLDivElement>(null)
  const [url, setUrl] = useState('')
  const [bad, setBad] = useState(false)
  const get = useRef(load)
  useEffect(() => {
    let dead = false
    let made = ''
    const eye = new IntersectionObserver((e) => {
      if (!e.some((x) => x.isIntersecting)) return
      eye.disconnect()
      get.current()
        .then((b) => { if (!dead) { made = URL.createObjectURL(new Blob([b])); setUrl(made) } })
        .catch(() => { if (!dead) setBad(true) })
    }, { rootMargin: '240px' })
    if (box.current) eye.observe(box.current)
    return () => { dead = true; eye.disconnect(); if (made) URL.revokeObjectURL(made) }
  }, [])
  return (
    <div ref={box} className="flex size-full items-center justify-center">
      {url ? <img src={url} alt={alt} className="size-full object-cover object-top" draggable={false} /> : bad && <HugeiconsIcon icon={File01Icon} className="size-6 text-muted" />}
    </div>
  )
}

export function Phone({ live, tabs }: { live: boolean; tabs: ReactNode }) {
  const [side, setSide] = useStored<Side>('phone.side', 'inbox')
  const [linked, setLinked] = useState(false)
  const [batches, setBatches] = useState<Batch[]>([])
  const [loaded, setLoaded] = useState(false)
  const [rev, setRev] = useState(0)
  const [busy, setBusy] = useState('')
  const [over, setOver] = useState(false)

  useEffect(() => {
    if (!isTauri()) return
    const offs = [listen('phone-changed', () => setRev((n) => n + 1)), listen<boolean>('phone-link', (e) => setLinked(e.payload))]
    return () => { for (const o of offs) void o.then((f) => f()) }
  }, [])

  useEffect(() => {
    if (!live || !isTauri()) return
    void invoke<boolean>('phone_linked').then(setLinked).catch(() => {})
    void invoke<Batch[]>('phone_batches').then(setBatches).catch((e) => toast(String(e))).finally(() => setLoaded(true))
  }, [live, rev])

  const act = useCallback(async (run: () => Promise<unknown>, done: string | ((got: unknown) => string) = '', doing = '') => {
    setBusy(doing)
    try {
      const got = await run()
      const t = typeof done === 'string' ? done : done(got)
      if (t) toast(t)
      return true
    } catch (e) {
      toast(String(e) === 'off' ? '手机上还没允许看照片' : String(e))
      return false
    } finally { setBusy('') }
  }, [])

  const send = useCallback((paths?: string[]) => act(() => invoke<number>('phone_send', { paths }), (n) => (n ? `已发到手机 ${String(n)} 个` : ''), '正在发'), [act])

  useEffect(() => {
    if (!live || !isTauri()) return
    const off = getCurrentWebview().onDragDropEvent(({ payload: p }) => {
      if (p.type === 'drop') { setOver(false); if (p.paths.length) void send(p.paths) }
      else setOver(p.type !== 'leave')
    })
    return () => { void off.then((f) => f()) }
  }, [live, send])

  return (
    <div className="bento-stage flex flex-col gap-4">
      <header className="flex flex-wrap items-center gap-2.5 px-1">
        {tabs}
        <Help title="手机">{HELP}</Help>
        <div className="ml-auto flex flex-wrap items-center gap-2.5">
          <Tag tone={linked ? 'green' : 'neutral'}>{linked ? '手机已连上' : '手机没连上'}</Tag>
          <ActionButton icon={<HugeiconsIcon icon={SentIcon} />} disabled={!linked || !!busy} onClick={() => void send()}>{busy || '发到手机'}</ActionButton>
        </div>
      </header>
      <div className="flex flex-wrap items-center gap-2.5 px-1">
        <SegmentTrack variant="inset" compact ariaLabel="看哪边" items={SIDES} value={side} onChange={setSide} />
      </div>
      {over && <div className="card px-6 py-10"><Empty>{linked ? '松手就发到手机' : '手机没连上，发不了'}</Empty></div>}
      {side === 'inbox' ? (
        <>
          {loaded && !batches.length && <div className="card px-6 py-10"><Empty>在手机相册里选好图，点分享，选「发到电脑」</Empty></div>}
          {batches.map((b) => <Inbox key={b.id} batch={b} act={act} />)}
        </>
      ) : <Album linked={linked} live={live} act={act} />}
    </div>
  )
}

type Act = (run: () => Promise<unknown>, done?: string | ((got: unknown) => string), doing?: string) => Promise<boolean>

function Inbox({ batch: b, act }: { batch: Batch; act: Act }) {
  const n = b.files.length
  return (
    <article className="item-card flex flex-col gap-3 px-4 py-3.5">
      <div className="grid grid-cols-3 gap-2 md:grid-cols-6">
        {b.files.slice(0, FACES).map((f, i) => (
          <div key={f.name} className="well relative aspect-square overflow-hidden" title={f.name}>
            {f.image
              ? <Lazy alt={f.name} load={() => invoke<ArrayBuffer>('phone_file', { id: b.id, name: f.name })} />
              : <div className="flex size-full flex-col items-center justify-center gap-1.5 px-2 text-center text-meta text-ink-2"><HugeiconsIcon icon={File01Icon} className="size-6 text-muted" /><span className="line-clamp-2 break-all">{f.name}</span></div>}
            {i === FACES - 1 && n > FACES && <span className="absolute right-1.5 bottom-1.5 rounded-full bg-surface px-2 py-0.5 text-meta font-medium text-ink">还有 {n - FACES} 个</span>}
          </div>
        ))}
      </div>
      <footer className="flex flex-wrap items-center gap-x-3 gap-y-2 text-meta text-muted tabular-nums">
        <span>{when(b.at)} · {n} 个 · {size(b.files.reduce((s, f) => s + f.bytes, 0))}{left(b.until)}</span>
        <span className="ml-auto flex items-center gap-1.5">
          <ActionButton icon={<HugeiconsIcon icon={Copy01Icon} />} disabled={!n} onClick={() => void act(() => invoke('phone_copy', { id: b.id, paths: false }), '已复制，可以直接粘贴')}>{n > 1 ? '复制全部' : '复制'}</ActionButton>
          <ActionButton iconOnly tone="quiet" aria-label="复制文件路径" title="复制文件路径" icon={<HugeiconsIcon icon={Link01Icon} />} disabled={!n} onClick={() => void act(() => invoke('phone_copy', { id: b.id, paths: true }), '已复制文件路径')} />
          <ActionButton iconOnly tone="quiet" aria-label="打开文件夹" title="打开文件夹" icon={<HugeiconsIcon icon={Folder01Icon} />} onClick={() => void act(() => invoke('phone_open', { id: b.id }))} />
          <ActionButton iconOnly tone="quiet" aria-label="删除" title="删除" icon={<HugeiconsIcon icon={Delete02Icon} />} onClick={() => void act(() => invoke('phone_delete', { id: b.id }))} />
        </span>
      </footer>
    </article>
  )
}

function Album({ linked, live, act }: { linked: boolean; live: boolean; act: Act }) {
  const [which, setWhich] = useStored<'all' | 'shots'>('phone.album', 'all')
  const [list, setList] = useState<Photo[]>([])
  const [more, setMore] = useState(false)
  const [why, setWhy] = useState('')
  const [picked, setPicked] = useState<number[]>([])
  const [doing, setDoing] = useState(false)
  const turn = useRef(0)

  const load = useCallback(async (offset: number) => {
    const mine = ++turn.current
    try {
      const got = await invoke<Photo[]>('photo_list', { shots: which === 'shots', offset, limit: PAGE })
      if (mine !== turn.current) return
      // 翻页期间手机又拍了新的，会错一位，按编号去重。
      setList((old) => (offset ? [...old, ...got.filter((p) => !old.some((o) => o.id === p.id))] : got))
      setMore(got.length === PAGE)
      setWhy('')
    } catch (e) {
      if (mine === turn.current) setWhy(String(e) === 'off' ? '打开手机山谷的设置，把「电脑上能看手机照片」打开' : String(e))
    }
  }, [which])

  useEffect(() => {
    if (!live || !isTauri()) return
    if (linked) void load(0)
    else setWhy('手机没连上，点亮手机屏幕再试')
  }, [linked, live, load])

  const flip = (id: number) => setPicked((p) => (p.includes(id) ? p.filter((x) => x !== id) : [...p, id]))
  const run = async (f: () => Promise<boolean>) => {
    setDoing(true)
    if (await f()) setPicked([])
    setDoing(false)
  }
  const saveTo = () => run(async () => {
    let dir: string | null = null
    if (!await act(async () => { dir = await invoke<string | null>('pick_folder') }) || !dir) return false
    return act(() => invoke('photo_save', { ids: picked, dir }), (n) => `已存 ${String(n)} 张`)
  })

  return (
    <>
      <div className="flex flex-wrap items-center gap-2.5 px-1">
        <SegmentTrack variant="inset" compact ariaLabel="看哪些照片" items={ALBUMS} value={which} onChange={(v) => { setWhich(v); setPicked([]); setList([]) }} />
        {picked.length > 0 && (
          <div className="ml-auto flex items-center gap-2">
            <span className="text-hint text-muted tabular-nums">选了 {picked.length} 张</span>
            <ActionButton tone="quiet" disabled={doing} onClick={() => setPicked([])}>取消</ActionButton>
            <ActionButton icon={<HugeiconsIcon icon={Folder01Icon} />} disabled={doing} onClick={() => void saveTo()}>存到文件夹</ActionButton>
            <ActionButton tone="primary" icon={<HugeiconsIcon icon={Copy01Icon} />} disabled={doing}
              onClick={() => void run(() => act(() => invoke('photo_copy', { ids: picked }), '已复制，可以直接粘贴'))}>{doing ? '正在取' : '复制'}</ActionButton>
          </div>
        )}
      </div>
      {why && <div className="card px-6 py-10"><Empty>{why}</Empty></div>}
      {!why && (
        <div className="grid grid-cols-4 gap-2 md:grid-cols-6 xl:grid-cols-8">
          {list.map((p) => {
            const on = picked.includes(p.id)
            return (
              <button key={p.id} type="button" aria-pressed={on} aria-label={`${p.name}，${when(p.at)}`} title={when(p.at)} onClick={() => flip(p.id)}
                className={`well relative aspect-square cursor-pointer overflow-hidden ${on ? 'outline-2 outline-offset-2 outline-brand' : ''}`}>
                <Lazy alt="" load={() => invoke<ArrayBuffer>('photo_thumb', { id: p.id })} />
                {on && <span className="absolute top-1.5 right-1.5 flex size-6 items-center justify-center rounded-full bg-brand text-white"><HugeiconsIcon icon={Tick02Icon} className="size-4" /></span>}
              </button>
            )
          })}
        </div>
      )}
      {!why && more && <div className="flex justify-center py-2"><ActionButton tone="quiet" onClick={() => void load(list.length)}>继续加载</ActionButton></div>}
    </>
  )
}
