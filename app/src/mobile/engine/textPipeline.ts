import { createMatcher, type AliasEntry } from '../../lib/alias'

export interface EffectiveDictionarySnapshot {
  version: number
  updatedAt: string
  sourceLabel: string
  entries: AliasEntry[]
}

export interface AudioChunkState {
  sampleRateHz: number
  chunkFrames: number
  overlapFrames: number
  totalFrames: number
  decodedCursorFrames: number
  retainedRawAudio: boolean
}

export interface PlannedAudioChunk {
  startFrame: number
  endFrame: number
  overlapped: boolean
}

export function createAudioChunkState(
  sampleRateHz = 16_000,
  chunkDurationMs = 15_000,
  overlapDurationMs = 1_200,
): AudioChunkState {
  return {
    sampleRateHz,
    chunkFrames: Math.round((sampleRateHz * chunkDurationMs) / 1000),
    overlapFrames: Math.round((sampleRateHz * overlapDurationMs) / 1000),
    totalFrames: 0,
    decodedCursorFrames: 0,
    retainedRawAudio: false,
  }
}

export function planNextAudioChunk(state: AudioChunkState, flush: boolean): PlannedAudioChunk | null {
  const pending = state.totalFrames - state.decodedCursorFrames
  if (pending <= 0) return null
  if (!flush && pending < state.chunkFrames) return null

  const overlapped = state.decodedCursorFrames > 0
  const startFrame = overlapped
    ? Math.max(0, state.decodedCursorFrames - state.overlapFrames)
    : 0
  const endFrame = flush
    ? state.totalFrames
    : Math.min(state.totalFrames, state.decodedCursorFrames + state.chunkFrames)

  return { startFrame, endFrame, overlapped }
}

export function settleAudioChunk(
  state: AudioChunkState,
  endFrame: number,
  succeeded: boolean,
): AudioChunkState {
  if (!succeeded) {
    return {
      ...state,
      retainedRawAudio: true,
    }
  }
  return {
    ...state,
    decodedCursorFrames: Math.max(state.decodedCursorFrames, endFrame),
    retainedRawAudio: false,
  }
}

const SPOKEN_DOT_RE = /([a-zA-Z0-9_-]+)\s*点\s*([a-zA-Z]{2,5})\b/g
const LEADING_FILLER_RE = /^(?:(?:嗯|呃|啊|那个|就是)[，,、\s]*)+/g
const STUTTER_RE = /(在|我|这|那|就|把)\1{2,}/g

export function normalizeValleyText(raw: string): string {
  let out = raw.trim()
  out = out.replace(LEADING_FILLER_RE, '')
  out = out.replace(SPOKEN_DOT_RE, '$1.$2')
  out = out.replace(STUTTER_RE, '$1')
  out = out.replace(/\s+/g, ' ').trim()
  return out
}

export function dropOverlap(prev: string, next: string): string {
  const a = prev.trimEnd()
  const b = next.trimStart()
  if (!a || !b) return b
  const maxOverlap = Math.min(a.length, b.length, 32)
  for (let len = maxOverlap; len >= 2; len -= 1) {
    if (a.slice(-len) === b.slice(0, len)) {
      return b.slice(len).replace(/^[，,、\s]+/, '')
    }
  }
  return b
}

export function runMobileFaithfulPipeline(
  chunks: Array<{ raw: string; overlapped: boolean }>,
  entries: AliasEntry[],
): { text: string; hits: string[]; overlapsTrimmed: number } {
  let merged = ''
  let overlapsTrimmed = 0

  for (const chunk of chunks) {
    const clean = normalizeValleyText(chunk.raw)
    if (!clean) continue
    if (!merged) {
      merged = clean
    } else if (chunk.overlapped) {
      const trimmed = dropOverlap(merged, clean)
      if (trimmed.length < clean.length) {
        overlapsTrimmed += 1
      }
      merged = trimmed ? `${merged}${trimmed}` : merged
    } else {
      merged = `${merged}${clean}`
    }
  }

  const matcher = createMatcher(entries)
  const segments = matcher.segment(merged)
  const hits = new Set<string>()
  const text = segments
    .map((seg) => {
      if (seg.hit && seg.hit !== seg.text) {
        hits.add(seg.hit)
        return seg.hit
      }
      return seg.hit ?? seg.text
    })
    .join('')

  return {
    text,
    hits: Array.from(hits),
    overlapsTrimmed,
  }
}

export function runMobilePolishSimulation(input: {
  faithfulText: string
  mode: 'faithful' | 'deep'
  hasKeystoreApiKey: boolean
  isOffline: boolean
}): {
  finalText: string
  usedPolish: boolean
  zeroNetworkCalls: boolean
  note: string
} {
  const { faithfulText, mode, hasKeystoreApiKey, isOffline } = input
  if (mode === 'faithful') {
    return {
      finalText: faithfulText,
      usedPolish: false,
      zeroNetworkCalls: true,
      note: '默认忠实听写（零网络请求）',
    }
  }
  if (isOffline) {
    return {
      finalText: faithfulText,
      usedPolish: false,
      zeroNetworkCalls: true,
      note: '离线，已用忠实稿',
    }
  }
  if (!hasKeystoreApiKey) {
    return {
      finalText: faithfulText,
      usedPolish: false,
      zeroNetworkCalls: true,
      note: '未配置 Key，已用忠实稿',
    }
  }

  // 模拟 DeepSeek-V4-Flash 轻量改口收敛（保留否定词、数字与专名）
  const cleaned = faithfulText
    .replace(/周四发[，,]?\s*(?:哦不|不对)[，,]?\s*/g, '')
    .replace(/在在在/g, '在')
    .replace(/，，+/g, '，')
    .trim()

  return {
    finalText: cleaned || faithfulText,
    usedPolish: true,
    zeroNetworkCalls: false,
    note: '已由 DeepSeek 整理',
  }
}
