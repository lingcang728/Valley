// 深度润色的用量与花费：Rust 在每次请求后按官网价格估算，写进历史的 meta_json.deep_usage。

export interface ApiUsage {
  model: string
  prompt: number
  hit: number
  miss: number
  completion: number
  /** 只有 DeepSeek 官方端点才估价；别家端点是 null。 */
  cost_yuan: number | null
  peak: boolean
}

/** 花费常常不到一分钱，按大小给够位数。 */
export function yuan(n: number): string {
  if (n === 0) return '¥0'
  if (n < 0.01) return '¥' + n.toFixed(4)
  if (n < 1) return '¥' + n.toFixed(3)
  return '¥' + n.toFixed(2)
}

export const count = (n: number) => Math.round(n).toLocaleString('zh-CN')

export function usageDetail(u: ApiUsage): string {
  const parts = [`输入 ${count(u.prompt)}（缓存命中 ${count(u.hit)}）`, `输出 ${count(u.completion)}`]
  if (u.cost_yuan !== null) parts.push(u.peak ? '高峰价' : '闲时价')
  if (u.model) parts.push(u.model)
  return parts.join(' · ')
}
