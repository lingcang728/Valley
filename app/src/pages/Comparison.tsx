import { useCallback, useEffect, useRef, useState } from 'react'
import { Channel, invoke } from '@tauri-apps/api/core'
import { isTauri, useConfig } from '@/lib/config'
import { Card, CardButton, Tag, useCardState } from './ui'

interface Comparison {
  raw: string[]
  afterDictionary: string
  finalText: string
  mode: 'faithful' | 'tidy'
  elapsedMs: number
}

const HELP = `#### 对照一次听写
先点「只看下一条」，再切到记事本，用平时的快捷键说一句示例。回到这张卡查看结果，不必开启录音日志。

- 识别原文：引擎返回的各段文字，未运行山谷的去重复等规则。换行分隔识别段。
- 规则与词典：整理重复、替换词条并排版后的文字。
- 最终结果：实际用于回填或显示在结果条的文字。跳过整理或保护原文时，可能与上一步相同。

只支持忠实听写和自然整理，不记录深度润色和选区改写。这里不会开启文件诊断，也不改变已有的剪贴板、学习或日志设置。`

function Stage({ title, text }: { title: string; text: string }) {
  return (
    <div className="well px-4 py-3">
      <dt className="mb-1 text-meta text-muted">{title}</dt>
      <dd data-glass-skip="" className="select-text text-body whitespace-pre-wrap [overflow-wrap:anywhere]">{text}</dd>
    </div>
  )
}

export function ComparisonCard() {
  const { centered } = useCardState()
  const [config] = useConfig()
  const [result, setResult] = useState<Comparison | null>(null)
  const [waiting, setWaiting] = useState(false)
  const [message, setMessage] = useState('')
  // Only the current opt-in may render text. No history, event broadcast or localStorage.
  const request = useRef<{ ticket: number; timeout: number } | null>(null)
  const clear = useCallback(() => {
    const current = request.current
    if (current) {
      request.current = null
      window.clearTimeout(current.timeout)
      void invoke('stop_observing', { ticket: current.ticket }).catch(() => {})
    }
    setResult(null)
    setWaiting(false)
    setMessage('')
  }, [])

  useEffect(() => {
    if (!centered) return
    window.addEventListener('pagehide', clear)
    return () => {
      window.removeEventListener('pagehide', clear)
      clear()
    }
  }, [clear, centered])

  const start = async () => {
    if (request.current || !centered) return
    const channel = new Channel<Comparison | null>()
    const ticket = channel.id
    const stop = () => invoke('stop_observing', { ticket }).catch(() => {})
    const active = { ticket, timeout: window.setTimeout(clear, 120_000) }
    request.current = active
    setMessage('')
    setWaiting(true)
    channel.onmessage = (sample) => {
      if (request.current !== active) return
      setWaiting(false)
      setResult(sample)
      if (!sample) {
        clear()
        setMessage('这次没有可对照的本地听写。')
      }
    }
    try {
      await invoke('observe_dictation', { channel })
      if (request.current !== active) void stop()
    } catch {
      if (request.current !== active) return
      clear()
      setMessage('未能开启对照，请重试。')
    }
  }

  const available = isTauri() && config.mode !== 'deep'
  return (
    <Card title="诊断" help={HELP} aside={
      waiting ? <Tag tone="amber">等待听写</Tag>
        : result ? <Tag tone="green">{result.mode === 'tidy' ? '自然整理' : '忠实听写'}</Tag>
        : <Tag>默认关闭</Tag>
    }>
      {result && centered ? (
        <>
          <div className="mb-3 flex items-center justify-between gap-3">
            <span className="text-hint text-muted">停止到结果 {result.elapsedMs} 毫秒 · 离开卡片即清除</span>
            <CardButton onClick={clear}>清除</CardButton>
          </div>
          <dl className="grid gap-2">
            <Stage title="识别原文" text={result.raw.join('\n')} />
            <Stage title="规则与词典" text={result.afterDictionary} />
            <Stage title="最终结果" text={result.finalText} />
          </dl>
        </>
      ) : (
        <div className="flex flex-1 flex-col items-center justify-center gap-4 text-center">
          <h3 className="text-label font-semibold">{waiting ? '请到输入框里说一句示例' : '看看哪一步改了你的话'}</h3>
          <p role="status" className="max-w-[23rem] text-body leading-relaxed text-muted">
            {message || (!isTauri() ? '在山谷桌面端里可以对照一次听写。'
              : !available ? '请先切到忠实听写或自然整理。'
              : waiting ? '回到这里对照原文、词典和最终结果。取消听写或离开卡片就会停止对照。'
              : '只在本机内存中对照下一条听写，不额外保存录音或文字。离开卡片或开启满 2 分钟就清除。')}
          </p>
          <CardButton disabled={!waiting && !available} onClick={waiting ? clear : () => void start()}>
            {waiting ? '取消对照' : '只看下一条'}
          </CardButton>
        </div>
      )}
    </Card>
  )
}
