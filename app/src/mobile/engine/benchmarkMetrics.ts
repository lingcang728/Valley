export interface DimensityBenchmarkReport {
  deviceModel: string
  executionTarget: string
  modelId: string
  coldStartMs: number
  p50ReleaseToReadyMs: number
  p95ReleaseToReadyMs: number
  peakRssMb: number
  consecutiveRunsMs: number[]
  earlyAvgMs: number
  lateAvgMs: number
  thermalDriftRatio: number
  thermalThrottled: boolean
}

export type BenchmarkProfile = 'steady' | 'throttled'

export function percentileNearestRank(sortedAsc: number[], quantile: number): number {
  if (sortedAsc.length === 0) return 0
  const idx = Math.min(
    sortedAsc.length - 1,
    Math.max(0, Math.ceil(quantile * sortedAsc.length) - 1),
  )
  return sortedAsc[idx]
}

export function summarizeDimensityBenchmark(input: {
  deviceModel: string
  executionTarget: string
  modelId: string
  coldStartMs: number
  consecutiveRunsMs: number[]
  peakRssKb: number
}): DimensityBenchmarkReport {
  const sorted = [...input.consecutiveRunsMs].sort((a, b) => a - b)
  const p50 = percentileNearestRank(sorted, 0.5)
  const p95 = percentileNearestRank(sorted, 0.95)

  const window = Math.min(3, input.consecutiveRunsMs.length)
  const earlySlice = input.consecutiveRunsMs.slice(0, window)
  const lateSlice = input.consecutiveRunsMs.slice(-window)

  const earlyAvg = Math.max(
    1,
    Math.round(earlySlice.reduce((sum, v) => sum + v, 0) / Math.max(1, earlySlice.length)),
  )
  const lateAvg = Math.round(
    lateSlice.reduce((sum, v) => sum + v, 0) / Math.max(1, lateSlice.length),
  )
  const thermalDriftRatio = Math.round((lateAvg / earlyAvg) * 100) / 100
  const peakRssMb = Math.round((input.peakRssKb / 1024) * 10) / 10

  return {
    deviceModel: input.deviceModel,
    executionTarget: input.executionTarget,
    modelId: input.modelId,
    coldStartMs: input.coldStartMs,
    p50ReleaseToReadyMs: p50,
    p95ReleaseToReadyMs: p95,
    peakRssMb,
    consecutiveRunsMs: [...input.consecutiveRunsMs],
    earlyAvgMs: earlyAvg,
    lateAvgMs: lateAvg,
    thermalDriftRatio,
    thermalThrottled: thermalDriftRatio >= 1.25,
  }
}

export function runSimulatedDimensityProfile(profile: BenchmarkProfile): DimensityBenchmarkReport {
  if (profile === 'throttled') {
    return summarizeDimensityBenchmark({
      deviceModel: 'OPPO Find X9 (PLJ110)',
      executionTarget: 'Dimensity-9500-ARM64-CPU',
      modelId: 'cohere-transcribe-2.0-nano-q8_0',
      coldStartMs: 1180,
      consecutiveRunsMs: [430, 445, 460, 495, 530, 575, 610, 650, 685, 710],
      peakRssKb: Math.round(694.4 * 1024),
    })
  }

  return summarizeDimensityBenchmark({
    deviceModel: 'OPPO Find X9 (PLJ110)',
    executionTarget: 'Dimensity-9500-ARM64-CPU',
    modelId: 'cohere-transcribe-2.0-nano-q8_0',
    coldStartMs: 1040,
    consecutiveRunsMs: [410, 422, 418, 430, 435, 440, 438, 448, 452, 456],
    peakRssKb: Math.round(642.5 * 1024),
  })
}
