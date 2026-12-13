// 页面共用的卡片框架、行、标签、问号与玻璃控件封装。
// 玻璃只用在控件和浮层上，卡片本体是普通元素。
// 所有玻璃控件始终保持挂载，不在翻卡起止时切换静态壳与真玻璃，彻底消除翻卡时的问号、开关与按钮闪烁。
import { createContext, Fragment, useContext, useEffect, useState, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Cancel01Icon, HelpCircleIcon } from '@hugeicons/core-free-icons'
import { GlassButton, GlassTabs, type GlassButtonProps, type GlassTabsProps } from '@/components/liquid-glass'
import { GlassPopover, GlassPopoverClose, GlassPopoverContent, GlassPopoverTitle, GlassPopoverTrigger } from '@/components/liquid-glass/glass-popover'
import { Switch } from '@/components/liquid-glass/controls/Switch'
import { usePopup } from '@/lib/popup'
import { useResolvedTheme } from '@/lib/theme'

/** 当前顶级页面是否处于可见状态（切走时页面常驻保活，暂停麦克风、诊断与预览动画）。 */
export const PageActiveContext = createContext(true)
export const usePageActive = () => useContext(PageActiveContext)

/** 卡叠内每张卡是否位于正中（仅用于开关麦克风采音等副效果，不再卸载控件）。 */
export interface CardContextValue {
  centered: boolean
}
export const CardContext = createContext<CardContextValue>({ centered: true })
export const useCardState = () => useContext(CardContext)

/** 按当前主题返回山谷品牌绿十六进制（Switch 只接受色值，不接受 CSS 变量）。 */
export function useBrandColor(): string {
  return useResolvedTheme() === 'dark' ? '#3f916e' : '#2f7a5d'
}

/** 一张卡的完整内容：标题、问号、右上角状态/控件直接挂在标题栏里，下面是撑满剩余高度的正文区。 */
export function Card({
  title,
  help,
  aside,
  children,
  className = '',
}: {
  title: string
  help?: ReactNode
  aside?: ReactNode
  children: ReactNode
  className?: string
}) {
  return (
    <>
      <header data-cover-head className="cover-head">
        <h2 data-glass-skip="" className="text-[19px] font-semibold tracking-tight">{title}</h2>
        {help && <Help title={title}>{help}</Help>}
        {aside && <div className="ml-auto flex items-center gap-2 text-hint text-muted">{aside}</div>}
      </header>
      <div data-cover-body className={`cover-body ${className}`}>
        <section className="flex min-h-full flex-col pt-3 pb-2">{children}</section>
      </div>
    </>
  )
}

/** 标签在左，值或控件在右。需要解释的放进右边的问号里，不在下面铺小字。 */
export function Row({ label, help, children }: { label: ReactNode; help?: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex min-h-14 items-center justify-between gap-6 border-t border-line py-2.5 first-of-type:border-t-0">
      <div className="flex min-w-0 items-center gap-2 text-label font-medium text-ink">
        <span data-glass-skip="" className="min-w-0 truncate">{label}</span>
        {help && <Help title={typeof label === 'string' ? label : undefined}>{help}</Help>}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  )
}

/** 问号：常驻真实 GlassPopover，和标题一起渲染，位置固定，翻卡不卸载、不重建、不闪烁。 */
export function Help({ title, children }: { title?: string; children: ReactNode }) {
  const popup = usePopup()
  return (
    <GlassPopover {...popup}>
      <GlassPopoverTrigger
        aria-label={title ? `${title}的说明` : '说明'}
        className="glass-fallback help-anchor !size-7 !px-0 !text-[13px] !font-semibold text-muted"
      >
        ?
      </GlassPopoverTrigger>
      <GlassPopoverContent over="edge" side="bottom" align="center" collisionPadding={20} className="w-[22rem] max-w-[calc(100vw-2.5rem)] rounded-[22px] px-5 pt-3.5 pb-5">
        <div className="mb-1 flex items-center gap-3">
          {title ? (
            <GlassPopoverTitle className="help-title !m-0 min-w-0 flex-1">
              <span className="help-mark">
                <HugeiconsIcon icon={HelpCircleIcon} size={16} />
              </span>
              {title}
            </GlassPopoverTitle>
          ) : (
            <span className="flex-1" />
          )}
          <GlassPopoverClose aria-label="关闭" className="!size-8 !px-0">
            <HugeiconsIcon icon={Cancel01Icon} />
          </GlassPopoverClose>
        </div>
        <div className="help-scroll">
          {typeof children === 'string' ? <Prose text={children} /> : <div className="prose-help">{children}</div>}
        </div>
      </GlassPopoverContent>
    </GlassPopover>
  )
}

/** 卡片内按钮：常驻真实 tinted 液态玻璃，零 drawDom 重采样，避免透出后卡字影与鼠标移动卡顿。 */
export function CardButton({ size = 'sm', material = 'tinted', className = '', ...rest }: GlassButtonProps) {
  return <GlassButton size={size} material={material} className={`glass-fallback bg-btn-neutral text-ink border border-line ${className}`} {...rest} />
}

/** 主题由玻璃引擎观察和重绘，保持分段控件及其焦点。 */
export function CardTabs<T extends string>(props: GlassTabsProps<T>) {
  return <GlassTabs {...props} />
}

/** 卡片内开关：常驻真实液态玻璃 Switch，不再翻卡卸载导致画布空白闪烁。 */
export function CardSwitch({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  const brand = useBrandColor()
  return <Switch label="" color={brand} checked={checked} onChange={onChange} />
}

/** 一小段 Markdown：空行分段，「- 」开头是列表，「#### 」是小标题，行内 **加粗** 和 `代码`。只认这几样，够问号用。 */
export function Prose({ text }: { text: string }) {
  const blocks = text.trim().split(/\n\s*\n/)
  return (
    <div className="prose-help">
      {blocks.map((b, i) => {
        let lines = b.split('\n').map((l) => l.trim())
        const head = lines[0].startsWith('#### ') ? lines[0].slice(5) : null
        if (head !== null) lines = lines.slice(1)
        const body = !lines.length ? null : lines.every((l) => l.startsWith('- ')) ? (
          <ul>
            {lines.map((l, j) => (
              <li key={j}>{inline(l.slice(2))}</li>
            ))}
          </ul>
        ) : (
          <p>{inline(lines.join(''))}</p>
        )
        return (
          <Fragment key={i}>
            {head !== null && <h4>{inline(head)}</h4>}
            {body}
          </Fragment>
        )
      })}
    </div>
  )
}

function inline(s: string): ReactNode {
  return s.split(/(\*\*[^*]+\*\*|`[^`]+`)/).map((part, i) =>
    part.startsWith('**') ? <strong key={i}>{part.slice(2, -2)}</strong> : part.startsWith('`') ? <code key={i}>{part.slice(1, -1)}</code> : <Fragment key={i}>{part}</Fragment>,
  )
}

const TONES = {
  neutral: 'bg-ink/[0.06] text-ink-2',
  green: 'bg-brand-soft text-brand-strong',
  amber: 'bg-amber-500/15 text-amber-900 dark:text-amber-200',
  blue: 'bg-sky-600/10 text-sky-800 dark:bg-sky-400/15 dark:text-sky-200',
  red: 'bg-rose-600/10 text-rose-800 dark:bg-rose-400/15 dark:text-rose-200',
}
export type Tone = keyof typeof TONES

export function Tag({ children, tone = 'neutral' }: { children: ReactNode; tone?: Tone }) {
  return <span className={`inline-flex h-7 items-center rounded-full px-3 text-meta font-medium whitespace-nowrap ${TONES[tone]}`}>{children}</span>
}

export function Stat({ label, value, tone }: { label: ReactNode; value: ReactNode; tone?: 'brand' }) {
  return (
    <div className="well px-4 py-3">
      <div className="text-meta text-muted">{label}</div>
      <div className={`mt-0.5 text-[22px] font-semibold tracking-tight tabular-nums ${tone === 'brand' ? 'text-brand-strong' : ''}`}>{value}</div>
    </div>
  )
}

/** 空状态：居中撑满卡片剩余区，让短内容卡片与同组卡片高度齐平时观感舒展自然。 */
export function Empty({ children, className = '' }: { children: ReactNode; className?: string }) {
  return <div className={`well flex flex-1 min-h-28 items-center justify-center px-4 py-6 text-center text-body text-muted ${className}`}>{children}</div>
}

/** 设置存在 localStorage，键名带 valley. 前缀。 */
export function useStored<T>(key: string, initial: T) {
  const [v, setV] = useState<T>(() => {
    try {
      const raw = localStorage.getItem(`valley.${key}`)
      return raw ? (JSON.parse(raw) as T) : initial
    } catch {
      return initial
    }
  })
  useEffect(() => {
    localStorage.setItem(`valley.${key}`, JSON.stringify(v))
  }, [key, v])
  return [v, setV] as const
}
