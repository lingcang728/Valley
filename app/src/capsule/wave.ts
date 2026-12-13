// 显示专用。弱底噪软衰减，随字音较快抬起、较慢回落，不改变录音或送识别的样本。
export class WaveEnvelope {
  private last = -Infinity
  private value = 0

  push(raw: number, now: number) {
    const dt = now - this.last
    this.last = now
    if (dt > 200) this.value = 0
    const input = Number.isFinite(raw) ? Math.min(1, Math.max(0, raw)) : 0
    const target = input < 0.25 ? input * input * 4 : input
    const tau = target > this.value ? 53 : 115
    const alpha = 1 - Math.exp(-Math.min(50, Math.max(0, dt)) / tau)
    this.value += (target - this.value) * alpha
    return this.value
  }
}

// 中心是最新音量，两侧保留最近约 400ms 的变化。
export class WaveHistory {
  private readonly samples = new Float32Array(11)
  private last = -Infinity

  push(value: number, now: number) {
    if (now - this.last > 200) this.samples.fill(0)
    this.last = now
    this.samples.copyWithin(1, 0, this.samples.length - 1)
    this.samples[0] = Number.isFinite(value) ? Math.min(1, Math.max(0, value)) : 0
  }

  // 相邻采样做加权平均，避免一个呼吸峰沿整排传成两根尖刺。
  smoothHeight(distance: number, radius: number, now: number) {
    const near = this.height(Math.max(0, distance - 1), radius, now)
    const far = this.height(Math.min(radius, distance + 1), radius, now)
    return 0.25 * near + 0.5 * this.height(distance, radius, now) + 0.25 * far
  }

  height(distance: number, radius: number, now: number) {
    const current = now - this.last <= 200 ? this.samples[distance] : 0
    return 0.12 + 0.88 * current * (1 - 0.62 * (distance / radius) ** 1.5)
  }
}
