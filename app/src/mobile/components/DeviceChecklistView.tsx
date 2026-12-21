import { useEffect, useState } from 'react'
import { HugeiconsIcon } from '@hugeicons/react'
import { Folder01Icon, PlayIcon, Tick02Icon } from '@hugeicons/core-free-icons'
import {
  ANDROID_PROJECT_FILES,
  CHECKLIST_GROUPS,
  FIND_X9_CHECKLIST,
  type ChecklistItem,
} from '../data/mobileFixtures'
import {
  runSimulatedDimensityProfile,
  type BenchmarkProfile,
  type DimensityBenchmarkReport,
} from '../engine/benchmarkMetrics'

const STORAGE_KEY = 'valley.mobile.findx9.checklist.v1'

export function DeviceChecklistView() {
  const [checked, setChecked] = useState<Record<string, boolean>>(() => {
    try {
      const raw = localStorage.getItem(STORAGE_KEY)
      return raw ? (JSON.parse(raw) as Record<string, boolean>) : {}
    } catch {
      return {}
    }
  })

  const [profile, setProfile] = useState<BenchmarkProfile>('steady')
  const [report, setReport] = useState<DimensityBenchmarkReport | null>(null)

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(checked))
    } catch {
      // ignore storage errors
    }
  }, [checked])

  const toggle = (id: string) => {
    setChecked((prev) => ({ ...prev, [id]: !prev[id] }))
  }

  const runBenchmark = (nextProfile: BenchmarkProfile = profile) => {
    setProfile(nextProfile)
    setReport(runSimulatedDimensityProfile(nextProfile))
  }

  const doneCount = FIND_X9_CHECKLIST.filter((item) => checked[item.id]).length
  const groups = Object.keys(CHECKLIST_GROUPS) as Array<ChecklistItem['group']>
  const maxRunMs = report ? Math.max(...report.consecutiveRunsMs, 1) : 1

  return (
    <div className="space-y-5">
      <section className="rounded-[22px] border border-line bg-card p-5 space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <h1 className="text-[19px] font-semibold tracking-tight text-ink">
            天玑 9500 ARM64 基线压测
          </h1>

          <div className="flex flex-wrap items-center gap-2">
            <div className="inline-flex rounded-[10px] border border-line bg-surface p-0.5">
              <button
                type="button"
                onClick={() => runBenchmark('steady')}
                className={`rounded-[8px] px-3 py-1.5 text-[13px] font-medium transition-colors ${
                  profile === 'steady' ? 'bg-card text-ink shadow-xs' : 'text-ink-2 hover:text-ink'
                }`}
              >
                平稳基线
              </button>
              <button
                type="button"
                onClick={() => runBenchmark('throttled')}
                className={`rounded-[8px] px-3 py-1.5 text-[13px] font-medium transition-colors ${
                  profile === 'throttled' ? 'bg-card text-ink shadow-xs' : 'text-ink-2 hover:text-ink'
                }`}
              >
                发热降速
              </button>
            </div>

            <button
              type="button"
              onClick={() => runBenchmark(profile)}
              className="inline-flex min-h-[38px] items-center gap-1.5 rounded-[10px] bg-brand px-4 py-2 text-[14px] font-medium text-white transition-colors hover:bg-brand-strong"
            >
              <HugeiconsIcon icon={PlayIcon} size={15} />
              <span>运行 10 次压测</span>
            </button>
          </div>
        </div>

        {report && (
          <div className="space-y-4">
            <div className="grid grid-cols-2 gap-3 sm:grid-cols-4">
              <div className="rounded-[14px] border border-line bg-surface px-4 py-3">
                <div className="text-[13px] text-ink-2">冷启动</div>
                <div className="mt-1 text-[20px] font-semibold text-ink tabular-nums">
                  {report.coldStartMs} ms
                </div>
              </div>
              <div className="rounded-[14px] border border-line bg-surface px-4 py-3">
                <div className="text-[13px] text-ink-2">松手 P50 / P95</div>
                <div className="mt-1 text-[20px] font-semibold text-ink tabular-nums">
                  {report.p50ReleaseToReadyMs} / {report.p95ReleaseToReadyMs} ms
                </div>
              </div>
              <div className="rounded-[14px] border border-line bg-surface px-4 py-3">
                <div className="text-[13px] text-ink-2">峰值内存</div>
                <div className="mt-1 text-[20px] font-semibold text-ink tabular-nums">
                  {report.peakRssMb.toFixed(1)} MB
                </div>
              </div>
              <div className="rounded-[14px] border border-line bg-surface px-4 py-3">
                <div className="text-[13px] text-ink-2">10 次降速比</div>
                <div
                  className={`mt-1 text-[20px] font-semibold tabular-nums ${
                    report.thermalThrottled ? 'text-danger' : 'text-brand-strong'
                  }`}
                >
                  {report.thermalDriftRatio.toFixed(2)}x {report.thermalThrottled ? '降速' : '稳定'}
                </div>
              </div>
            </div>

            <div className="rounded-[14px] border border-line bg-surface p-4">
              <div className="grid grid-cols-10 items-end gap-2">
                {report.consecutiveRunsMs.map((ms, idx) => {
                  const pct = Math.max(18, Math.round((ms / maxRunMs) * 100))
                  const isLate = idx >= 7 && report.thermalThrottled
                  return (
                    <div key={idx} className="flex flex-col items-center gap-1.5">
                      <span className="text-[11px] font-medium text-ink-2 tabular-nums">{ms}</span>
                      <div className="flex h-16 w-full items-end">
                        <div
                          style={{ height: `${pct}%` }}
                          className={`w-full rounded-t-[6px] transition-all ${
                            isLate ? 'bg-danger/85' : 'bg-brand/85'
                          }`}
                        />
                      </div>
                      <span className="text-[11px] text-muted tabular-nums">#{idx + 1}</span>
                    </div>
                  )
                })}
              </div>
            </div>
          </div>
        )}
      </section>

      <section className="rounded-[22px] border border-line bg-card p-5">
        <div className="flex flex-wrap items-baseline justify-between gap-2">
          <h2 className="text-[19px] font-semibold tracking-tight text-ink">
            OPPO Find X9 (PLJ110) 验收清单
          </h2>
          <span className="text-[14px] font-semibold text-brand-strong tabular-nums">
            {doneCount} / {FIND_X9_CHECKLIST.length}
          </span>
        </div>

        <div className="mt-4 space-y-4">
          {groups.map((groupKey) => {
            const items = FIND_X9_CHECKLIST.filter((i) => i.group === groupKey)
            return (
              <div key={groupKey} className="space-y-2">
                <h2 className="text-[14px] font-semibold text-ink-2">{CHECKLIST_GROUPS[groupKey]}</h2>
                <ul className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-surface">
                  {items.map((item) => {
                    const isDone = Boolean(checked[item.id])
                    return (
                      <li key={item.id}>
                        <button
                          type="button"
                          role="checkbox"
                          aria-checked={isDone}
                          onClick={() => toggle(item.id)}
                          className="flex min-h-[50px] w-full items-center gap-3 px-4 py-3 text-left transition-colors hover:bg-inset/70"
                        >
                          <span
                            aria-hidden="true"
                            className={`flex size-5 shrink-0 items-center justify-center rounded-[6px] border transition-colors ${
                              isDone ? 'border-brand bg-brand text-white' : 'border-line-strong bg-card'
                            }`}
                          >
                            {isDone && <HugeiconsIcon icon={Tick02Icon} size={13} />}
                          </span>
                          <span className={`min-w-0 flex-1 text-[15px] font-medium ${isDone ? 'line-through text-muted' : 'text-ink'}`}>
                            {item.title}
                          </span>
                        </button>
                      </li>
                    )
                  })}
                </ul>
              </div>
            )
          })}
        </div>
      </section>

      <section className="rounded-[22px] border border-line bg-card p-5 space-y-3">
        <div className="flex items-center gap-2">
          <HugeiconsIcon icon={Folder01Icon} size={18} className="text-brand" />
          <h2 className="text-[16px] font-semibold text-ink">Android 工程文件</h2>
        </div>

        <ul className="divide-y divide-line overflow-hidden rounded-[14px] border border-line bg-surface">
          {ANDROID_PROJECT_FILES.map((file) => (
            <li key={file.path} className="px-4 py-3">
              <span className="font-mono text-[14px] font-medium text-ink break-all">{file.path}</span>
            </li>
          ))}
        </ul>
      </section>
    </div>
  )
}

