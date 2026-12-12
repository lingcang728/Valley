// 电平显示与轻声测试（plan.md 第 6 节）。
//
// 旧做法是「先校准，再按校准值画电平」：校准取的是逐帧（21 ms）分贝的 90 分位，抓到的是峰值，
// 于是轻声永远够不到「正常」，校准完反而比不校准还难看；而且校准结果只存在网页里，后端录音根本没用到。
// 现在电平和胶囊用同一套自适应算法（后端 audio.rs 的 level_of）：量程跟着底噪走，不需要校准。
// 「轻声测试」只回答一个问题：你的轻声比底噪高多少，够不够认。

export type Hearing = 'silent' | 'faint' | 'normal'

export const HEARING_LABEL: Record<Hearing, string> = {
  silent: '没声音',
  faint: '很轻',
  normal: '正常',
}

const toDb = (rms: number) => (rms > 0 ? Math.max(-100, 20 * Math.log10(rms)) : -100)

function rmsOf(buf: Float32Array): number {
  let s = 0
  for (let i = 0; i < buf.length; i++) s += buf[i] * buf[i]
  return Math.sqrt(s / buf.length)
}

export function percentile(xs: number[], p: number): number {
  if (!xs.length) return -100
  const s = [...xs].sort((a, b) => a - b)
  return s[Math.min(s.length - 1, Math.max(0, Math.round((p / 100) * (s.length - 1))))]
}

/**
 * 自适应电平：底噪从第一帧开始估，落得快、涨得慢（每秒约 0.5 dB）；底噪 +4 dB 起、再往上 22 dB 满格，最后开平方。
 * 和后端胶囊波形是同一套数，这里看到多高，胶囊里就多高。
 */
export class Envelope {
  floor = NaN
  level = 0
  db = -100
  push(db: number, dtMs: number) {
    this.db = db
    this.floor = Number.isNaN(this.floor) || db < this.floor ? Math.max(db, -90) : Math.min(this.floor + 0.0005 * dtMs, -30)
    const lv = Math.sqrt(Math.min(1, Math.max(0, (db - (this.floor + 4)) / 22)))
    // 起得快、落得慢：一个字说完不会立刻塌下去。
    this.level += (lv - this.level) * (lv > this.level ? 0.6 : 0.18)
    return this.level
  }
  get hearing(): Hearing {
    const above = this.db - this.floor
    if (!(above >= 4)) return 'silent'
    return above < 14 ? 'faint' : 'normal'
  }
}

/** 打开一个输入设备并持续回调分贝，约每 50 ms 一次（不跟着屏幕刷新率跑，免得电平条抖得太快）。返回关闭函数。 */
export async function openMeter(deviceId: string | undefined, onDb: (db: number, dtMs: number) => void): Promise<() => void> {
  const stream = await navigator.mediaDevices.getUserMedia({
    // 轻声要原样拿到：关掉浏览器自带的自动增益、降噪和回声消除，和后端录音一致。
    audio: { deviceId: deviceId ? { exact: deviceId } : undefined, autoGainControl: false, noiseSuppression: false, echoCancellation: false },
  })
  let ctx: AudioContext | undefined
  try {
    ctx = new AudioContext()
  const src = ctx.createMediaStreamSource(stream)
  const an = ctx.createAnalyser()
  an.fftSize = 2048
  src.connect(an)
  const buf = new Float32Array(an.fftSize)
  const id = window.setInterval(() => {
    an.getFloatTimeDomainData(buf)
    onDb(toDb(rmsOf(buf)), 50)
  }, 50)
  return () => {
    clearInterval(id)
    stream.getTracks().forEach((t) => t.stop())
    void ctx?.close()
  }
  } catch (error) {
    stream.getTracks().forEach(track => track.stop())
    void ctx?.close()
    throw error
  }
}

export interface WhisperTest {
  /** 安静时的电平，dBFS。 */
  floor: number
  /** 轻声说话时的典型电平（有声帧的中位数），dBFS。 */
  speech: number
  at: string
}

export type Verdict = { tone: 'green' | 'amber' | 'red'; label: string }

/** 安静段取 30 分位当底噪；说话段只看高出底噪 6 dB 的帧，取中位数当轻声电平（不取峰值）。 */
export function whisperTest(quiet: number[], speaking: number[]): WhisperTest | { error: string } {
  const floor = percentile(quiet, 30)
  const voiced = speaking.filter((d) => d > floor + 6)
  if (voiced.length < 6) return { error: '没听到比底噪明显高的声音，换个设备或稍微大声一点再试' }
  return { floor, speech: percentile(voiced, 50), at: new Date().toISOString() }
}

/** 轻声比底噪高多少：15 dB 以上识别稳，8 到 15 dB 能认但容易漏字，再低就该调高 Relay 的增益了。 */
export function verdict(t: WhisperTest): Verdict {
  const margin = t.speech - t.floor
  if (margin >= 15) return { tone: 'green', label: '电平充足' }
  if (margin >= 8) return { tone: 'amber', label: '电平偏低' }
  return { tone: 'red', label: '接近底噪' }
}
