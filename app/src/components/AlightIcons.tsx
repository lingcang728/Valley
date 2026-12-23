import { HugeiconsIcon, type IconSvgElement } from '@hugeicons/react'
import {
  Add01Icon,
  Analytics01Icon,
  ArrowDown01Icon,
  ArrowLeft01Icon,
  ArrowLeft02Icon,
  ArrowRight01Icon,
  ArrowUp01Icon,
  Cancel01Icon,
  CheckmarkCircle02Icon,
  ComputerIcon,
  Copy01Icon,
  Delete02Icon,
  Download04Icon,
  FilterIcon,
  HelpCircleIcon,
  Layers01Icon,
  Mic01Icon,
  Moon02Icon,
  PauseIcon,
  PlayIcon,
  RefreshIcon,
  Search01Icon,
  Sun03Icon,
  Tick02Icon,
  TransactionHistoryIcon,
} from '@hugeicons/core-free-icons'
import type { IconComponent } from '@alightjs/react'

const ICONS: Record<string, IconSvgElement> = {
  // Alight 内置组件使用的图标名
  x: Cancel01Icon,
  close: Cancel01Icon,
  grid: Layers01Icon,
  'chevron-right': ArrowRight01Icon,
  'chevron-down': ArrowDown01Icon,
  'chevron-up': ArrowUp01Icon,
  'chevron-left': ArrowLeft01Icon,
  search: Search01Icon,
  check: Tick02Icon,

  // 山谷页面与控件图标名
  sun: Sun03Icon,
  moon: Moon02Icon,
  monitor: ComputerIcon,
  help: HelpCircleIcon,
  mic: Mic01Icon,
  insights: Analytics01Icon,
  history: TransactionHistoryIcon,
  layers: Layers01Icon,
  filter: FilterIcon,
  copy: Copy01Icon,
  play: PlayIcon,
  pause: PauseIcon,
  refresh: RefreshIcon,
  trash: Delete02Icon,
  download: Download04Icon,
  plus: Add01Icon,
  back: ArrowLeft02Icon,
  verified: CheckmarkCircle02Icon,
}

export const AlightIcon: IconComponent = ({ name, size = 16 }) => {
  const icon = ICONS[name]
  if (!icon) return null
  return <HugeiconsIcon icon={icon} size={size} />
}
