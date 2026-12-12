// 录新快捷键。
//
// 原来只靠后端的低级键盘钩子录：可山谷自己的设置窗口在前台时，钩子有时看不到按键（plan.md 5.3 记过这个现象），
// 于是点了「改」按什么都没反应，10 秒后超时，快捷键改不了。现在两路一起等：
// 钩子看到了就由它吞掉按键、交出结果；钩子没看到，按键就落到这个窗口里，由网页自己记下，再通知后端停止等待。
import { invoke } from '@tauri-apps/api/core'

const CODE_VK: Record<string, number> = {
  ControlLeft: 0xa2, ControlRight: 0xa3, AltLeft: 0xa4, AltRight: 0xa5, ShiftLeft: 0xa0, ShiftRight: 0xa1, MetaLeft: 0x5b, MetaRight: 0x5c,
  Space: 0x20, Escape: 0x1b, Enter: 0x0d, Tab: 0x09, Backspace: 0x08, CapsLock: 0x14,
  Insert: 0x2d, Delete: 0x2e, Home: 0x24, End: 0x23, PageUp: 0x21, PageDown: 0x22,
  ArrowLeft: 0x25, ArrowUp: 0x26, ArrowRight: 0x27, ArrowDown: 0x28,
  Semicolon: 0xba, Equal: 0xbb, Comma: 0xbc, Minus: 0xbd, Period: 0xbe, Slash: 0xbf, Backquote: 0xc0, BracketLeft: 0xdb, Backslash: 0xdc, BracketRight: 0xdd, Quote: 0xde,
}

export function codeToVk(code: string): number | null {
  if (code in CODE_VK) return CODE_VK[code]
  let m = /^Key([A-Z])$/.exec(code)
  if (m) return m[1].charCodeAt(0)
  m = /^Digit([0-9])$/.exec(code)
  if (m) return 0x30 + Number(m[1])
  m = /^F([0-9]{1,2})$/.exec(code)
  if (m && Number(m[1]) >= 1 && Number(m[1]) <= 24) return 0x6f + Number(m[1])
  return null
}

/** 等用户按下一组键再全部松开，返回按下的先后顺序。只按 Esc 或 10 秒没按返回空。 */
export function captureHotkey(): Promise<number[]> {
  return new Promise((resolve) => {
    const list: number[] = []
    const down = new Set<number>()
    let done = false
    const finish = (keys: number[], fromPage: boolean) => {
      if (done) return
      done = true
      window.removeEventListener('keydown', onDown, true)
      window.removeEventListener('keyup', onUp, true)
      if (fromPage) void invoke('cancel_capture').catch(() => {})
      resolve(keys.length === 1 && keys[0] === 0x1b ? [] : keys)
    }
    const onDown = (e: KeyboardEvent) => {
      e.preventDefault()
      e.stopPropagation()
      const vk = codeToVk(e.code)
      if (vk === null) return
      down.add(vk)
      if (!list.includes(vk)) list.push(vk)
    }
    const onUp = (e: KeyboardEvent) => {
      e.preventDefault()
      e.stopPropagation()
      const vk = codeToVk(e.code)
      if (vk === null) return
      down.delete(vk)
      if (!down.size && list.length) finish([...list], true)
    }
    window.addEventListener('keydown', onDown, true)
    window.addEventListener('keyup', onUp, true)
    invoke<number[]>('capture_hotkey')
      .then((keys) => finish(keys, false))
      .catch(() => finish([], false))
  })
}
