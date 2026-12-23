// 山谷 Valley 共用页面基元：基于 @alightjs/react 与 @alightjs/core。
import { forwardRef, useEffect, useId, useRef, useState, type ButtonHTMLAttributes, type InputHTMLAttributes, type ReactNode } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { ArrowDown01Icon, Cancel01Icon } from '@hugeicons/core-free-icons'
import { GlassMenu, GlassPopover, GlassSwitch, RollingNumber, type GlassPopoverHandle } from '@alightjs/react'

/** Bento 分卡容器：开阔画布上的独立圆角卡片，支持标题、副标、问号与右侧操作槽。 */
export function BentoCard({
  title,
  subtitle,
  help,
  actions,
  className = '',
  bodyClassName = '',
  index = 0,
  children,
}: {
  title?: ReactNode
  subtitle?: ReactNode
  help?: ReactNode
  actions?: ReactNode
  className?: string
  bodyClassName?: string
  index?: number
  children: ReactNode
}) {
  return (
    <section
      className={`card stagger-in px-5 py-5 lg:px-6 ${className}`}
      style={{ '--i': index } as React.CSSProperties}
    >
      {(title || actions) && (
        <header className="mb-4 flex flex-wrap items-center gap-2.5">
          <div className="min-w-0">
            <div className="flex items-center gap-2">
              {title && <h3 className="text-section font-semibold text-ink">{title}</h3>}
              {help && <Help title={typeof title === 'string' ? title : undefined}>{help}</Help>}
            </div>
            {subtitle && <p className="mt-0.5 text-meta text-muted">{subtitle}</p>}
          </div>
          {actions && <div className="ml-auto flex shrink-0 flex-wrap items-center gap-2">{actions}</div>}
        </header>
      )}
      <div className={bodyClassName}>{children}</div>
    </section>
  )
}

/** 标签在左，值或控件在右。需要解释的放进标题旁问号（Alight GlassPopover 原位形变），不在下面铺小字。 */
export function Row({ label, help, children }: { label: ReactNode; help?: ReactNode; children?: ReactNode }) {
  return (
    <div className="flex min-h-14 items-center justify-between gap-6 border-t border-line py-2.5 first-of-type:border-t-0">
      <div className="flex min-w-0 items-center gap-2 text-label font-medium text-ink">
        <span className="min-w-0 truncate">{label}</span>
        {help && <Help title={typeof label === 'string' ? label : undefined}>{help}</Help>}
      </div>
      <div className="flex shrink-0 items-center gap-2">{children}</div>
    </div>
  )
}

/** 问号说明：使用 Alight GlassPopover，从按钮原位长出、下拉抓手或 Esc 原路缩回。 */
export function Help({ title, children }: { title?: string; children: ReactNode }) {
  const [open, setOpen] = useState(false)
  const triggerRef = useRef<HTMLButtonElement | null>(null)
  const popRef = useRef<GlassPopoverHandle | null>(null)
  const titleId = useId()
  const markdown = typeof children === 'string' ? children : undefined

  useEffect(() => {
    if (!open) return
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return
      e.preventDefault()
      e.stopPropagation()
      void popRef.current?.close()
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [open])

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        className="valley-help-btn"
        aria-label={title ? `${title}的说明` : '说明'}
        aria-expanded={open}
        onClick={() => setOpen(true)}
      >
        ?
      </button>
      {open && (
        <GlassPopover
          ref={popRef}
          anchor={triggerRef.current}
          labelledby={title ? titleId : undefined}
          title={title}
          icon="help"
          width={360}
          markdown={markdown}
          onClose={() => setOpen(false)}
        >
          {markdown ? undefined : <div className="text-hint leading-relaxed text-ink-2">{children}</div>}
        </GlassPopover>
      )}
    </>
  )
}

export interface ActionButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  tone?: 'default' | 'primary' | 'danger' | 'quiet'
  size?: 'sm' | 'md'
  icon?: ReactNode
  iconOnly?: boolean
}

/** 统一等高按钮基元：sm=32px、md=36px，彻底消除 primary/danger/default 混排高度不一致。 */
export const ActionButton = forwardRef<HTMLButtonElement, ActionButtonProps>(function ActionButton(
  { tone = 'default', size = 'sm', icon, iconOnly = false, className = '', children, type = 'button', ...rest },
  ref,
) {
  const toneClass =
    tone === 'primary'
      ? 'valley-btn-primary'
      : tone === 'danger'
        ? 'valley-btn-danger'
        : tone === 'quiet'
          ? 'valley-btn-quiet'
          : 'valley-btn-default'
  const sizeClass = size === 'md' ? 'valley-btn-md' : 'valley-btn-sm'
  const iconClass = iconOnly ? 'valley-btn-icon' : ''
  const svgTint = tone === 'default' && !iconOnly ? 'text-brand' : ''

  return (
    <button
      ref={ref}
      type={type}
      className={`valley-btn ${toneClass} ${sizeClass} ${iconClass} ${className}`}
      {...rest}
    >
      {icon && <span className={`inline-flex shrink-0 items-center [&_svg]:size-4 ${svgTint}`}>{icon}</span>}
      {children}
    </button>
  )
})

export interface SelectOption {
  value: string
  label: string
  menuLabel?: string
}

/** 下拉选择器：基于 Alight GlassMenu（支持点击选择，也支持按住按钮往下拖到目标项松手即选）。 */
export function SelectMenu({
  value,
  options,
  onChange,
  label,
  display,
  icon,
  width = 240,
  className = '',
}: {
  value: string
  options: readonly SelectOption[]
  onChange: (value: string) => void
  label: string
  display?: string
  icon?: ReactNode
  width?: number
  className?: string
}) {
  const [open, setOpen] = useState(false)
  const triggerRef = useRef<HTMLButtonElement | null>(null)
  const openedByDownRef = useRef(false)
  const current = options.find((o) => o.value === value)
  const text = display ?? current?.label ?? ''

  return (
    <>
      <button
        ref={triggerRef}
        type="button"
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onPointerDown={(e) => {
          if (e.button !== 0 || open) return
          openedByDownRef.current = true
          setOpen(true)
        }}
        onClick={() => {
          if (openedByDownRef.current) {
            openedByDownRef.current = false
            return
          }
          setOpen((v) => !v)
        }}
        className={`valley-btn valley-btn-default valley-btn-sm max-w-64 ${className}`}
      >
        {icon && <span className="inline-flex shrink-0 items-center text-brand [&_svg]:size-4">{icon}</span>}
        <span className="min-w-0 truncate">{text}</span>
        <HugeiconsIcon icon={ArrowDown01Icon} size={15} className="shrink-0 text-muted" />
      </button>
      <GlassMenu
        open={open}
        anchor={triggerRef.current}
        label={label}
        width={width}
        items={options.map((o) => ({
          key: o.value,
          label: o.menuLabel ?? o.label,
          icon: o.value === value ? 'check' : undefined,
        }))}
        onSelect={(key) => onChange(key)}
        onClose={() => {
          openedByDownRef.current = false
          setOpen(false)
        }}
      />
    </>
  )
}

export interface TextInputProps extends Omit<InputHTMLAttributes<HTMLInputElement>, 'size' | 'onChange'> {
  value: string
  onValueChange: (value: string) => void
  size?: 'sm' | 'md'
  start?: ReactNode
  clearLabel?: string
  inputClassName?: string
}

/** 凹槽输入框：基于 Alight .al-inset 材质，带可选前导图标与一键清空。 */
export const TextInput = forwardRef<HTMLInputElement, TextInputProps>(function TextInput(
  { value, onValueChange, size = 'md', start, clearLabel = '清空', className = '', inputClassName = '', ...rest },
  ref,
) {
  const height = size === 'sm' ? 'h-8 text-hint' : 'h-10 text-body'
  return (
    <div className={`al-inset relative flex items-center gap-2 px-3 focus-within:ring-2 focus-within:ring-[var(--al-focus)] ${height} ${className}`}>
      {start && <span className="inline-flex shrink-0 items-center text-muted [&_svg]:size-4">{start}</span>}
      <input
        ref={ref}
        value={value}
        onChange={(e) => onValueChange(e.target.value)}
        className={`min-w-0 flex-1 bg-transparent text-ink outline-none placeholder:text-faint ${inputClassName}`}
        {...rest}
      />
      {value && (
        <button
          type="button"
          aria-label={clearLabel}
          onClick={() => onValueChange('')}
          className="inline-flex size-5 shrink-0 items-center justify-center rounded-full text-faint transition-colors hover:bg-ink/8 hover:text-ink"
        >
          <HugeiconsIcon icon={Cancel01Icon} size={13} />
        </button>
      )}
    </div>
  )
})

/** 开关：基于 Alight GlassSwitch（支持点按与按住左右拖动）。 */
export function CardSwitch({
  checked,
  onChange,
  ariaLabel,
  disabled,
}: {
  checked: boolean
  onChange: (v: boolean) => void
  ariaLabel?: string
  disabled?: boolean
}) {
  return <GlassSwitch checked={checked} onChange={onChange} ariaLabel={ariaLabel} disabled={disabled} />
}

const TONES = {
  neutral: 'bg-ink/[0.065] text-ink-2',
  green: 'bg-brand-soft text-brand-strong',
  amber: 'bg-amber-500/15 text-amber-900 dark:text-amber-200',
  blue: 'bg-sky-600/10 text-sky-800 dark:bg-sky-400/15 dark:text-sky-200',
  red: 'bg-rose-600/10 text-rose-800 dark:bg-rose-400/15 dark:text-rose-200',
}
export type Tone = keyof typeof TONES

export function Tag({ children, tone = 'neutral' }: { children: ReactNode; tone?: Tone }) {
  return <span className={`inline-flex h-6 items-center rounded-full px-2.5 text-meta font-medium whitespace-nowrap ${TONES[tone]}`}>{children}</span>
}

/** 凹槽轻量统计块（卡片内部使用） */
export function Stat({
  label,
  value,
  tone,
  roll = false,
}: {
  label: ReactNode
  value: ReactNode
  tone?: 'brand'
  roll?: boolean
}) {
  return (
    <div className="well px-4 py-3">
      <div className="text-meta text-muted">{label}</div>
      <div className={`display-num mt-0.5 text-[22px] font-semibold ${tone === 'brand' ? 'text-brand-strong' : 'text-ink'}`}>
        {roll && typeof value === 'string' ? <RollingNumber value={value} /> : value}
      </div>
    </div>
  )
}

/** 独立 Bento 大指标卡（洞察首页顶排使用） */
export function StatCard({
  label,
  value,
  meta,
  tone,
  roll = false,
  index = 0,
}: {
  label: ReactNode
  value: ReactNode
  meta?: ReactNode
  tone?: 'brand'
  roll?: boolean
  index?: number
}) {
  return (
    <div
      className={`card stagger-in flex flex-col justify-between px-5 py-4 ${
        tone === 'brand'
          ? 'bg-[radial-gradient(240px_120px_at_0%_0%,rgb(69_160_122_/_0.14),transparent_72%),var(--mat-card)]'
          : ''
      }`}
      style={{ '--i': index } as React.CSSProperties}
    >
      <div className="text-meta font-medium text-muted">{label}</div>
      <div className={`display-num mt-1.5 text-display font-semibold ${tone === 'brand' ? 'text-brand-strong' : 'text-ink'}`}>
        {roll && typeof value === 'string' ? <RollingNumber value={value} /> : value}
      </div>
      {meta && <div className="mt-1.5 text-meta text-faint">{meta}</div>}
    </div>
  )
}

/** 空状态块 */
export function Empty({ children, className = '' }: { children: ReactNode; className?: string }) {
  return <div className={`well flex min-h-28 flex-1 items-center justify-center px-5 py-6 text-center text-body text-muted ${className}`}>{children}</div>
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
    try {
      localStorage.setItem(`valley.${key}`, JSON.stringify(v))
    } catch {
      // ignore storage errors
    }
  }, [key, v])
  return [v, setV] as const
}
