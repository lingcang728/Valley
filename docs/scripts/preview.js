// Isolated, synthetic input sources for capture.py. Never loaded by Valley.
(() => {
  let ms = 0
  let id = 0
  const frames = new Map()
  const timers = new Map()
  const animations = new WeakMap()
  const callbacks = new Map()
  const events = new Map()
  const start = Date.now()
  const cursor = document.createElement('div')
  const point = document.createElement('div')
  cursor.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;top:-2px;left:-3px;width:21px;height:27px;filter:drop-shadow(0 1px 2px #1115);transform-origin:3px 2px'
  cursor.innerHTML = '<svg viewBox="0 0 21 27"><path fill="#19251f" stroke="white" stroke-linejoin="round" stroke-width="1.6" d="M3 2V22L8.5 16.9L12.4 25L16 23.3L12.1 15.4L19 15Z"/></svg>'
  point.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483646;top:-26px;left:-26px;width:52px;height:52px;border:2px solid #37a378;border-radius:50%;background:#a7f3d040'
  let clickAt = -Infinity
  let press = false
  let quietSince = -Infinity
  let ball = 'hidden'

  window.requestAnimationFrame = fn => { frames.set(++id, fn); return id }
  window.cancelAnimationFrame = key => frames.delete(key)
  performance.now = () => ms
  Date.now = () => start + ms
  for (const kind of ['Timeout', 'Interval']) {
    window['set' + kind] = (fn, delay, ...args) => {
      const d = Math.max(1, Number(delay) || 0)
      timers.set(++id, { next: ms + d, repeat: kind === 'Interval' ? d : 0, fn, args })
      return id
    }
    window['clear' + kind] = key => timers.delete(key)
  }

  // Drive the app's own RMS / envelope / whisper test with generated PCM samples.
  // Neither getUserMedia nor enumerateDevices touches an actual input device.
  Object.defineProperty(navigator, 'mediaDevices', { value: {
    getUserMedia: async () => ({ getTracks: () => [] }),
    enumerateDevices: async () => []
  } })
  window.AudioContext = class {
    createMediaStreamSource() { return { connect() {} } }
    createAnalyser() {
      return {
        getFloatTimeDomainData(buf) {
          const db = ms - quietSince < 2070 ? -60 + Math.sin(ms / 93) :
            -51 + 26 * Math.abs(Math.sin(ms / 250)) + 6 * Math.sin(ms / 70) + 4 * Math.cos(ms / 33)
          const peak = Math.SQRT2 * 10 ** (db / 20)
          for (let i = 0; i < buf.length; ++i) buf[i] = peak * Math.sin(i * Math.PI / 64)
        }
      }
    }
    async close() {}
  }

  function changeBall(state) {
    ball = state
    events.get('capsule')({ payload: { state, orb: 1, text: '', note: '' } })
  }

  // Render built-in desktop components without a native bridge or real downloads.
  function previewDesktop() {
    window.__TAURI_INTERNALS__ = {
      transformCallback(fn) { callbacks.set(++id, fn); return id },
      async invoke(cmd, arg) {
        switch (cmd) {
          case 'plugin:event|listen':
            events.set(arg.event, callbacks.get(arg.handler))
            return arg.handler
          case 'ball_start': return changeBall('listening')
          case 'capsule_done': return changeBall('working')
          case 'ball_dismiss':
          case 'capsule_cancel': return changeBall('hidden')
          case 'get_config': return { mode: 'faithful' }
          case 'get_polish_status': return { state: 'off', detail: '' }
          case 'get_decisions': return { accept: {}, canonical: {}, sound_alike: false }
          case 'model_status': return {
            weight: 'missing', path: 'runtime/', target: 'models/', managed: false,
            blocked: false, missingEngine: [],
            job: { active: false, cancelling: false, received: 0, source: null, error: null }
          }
          default: throw new Error('Unexpected preview request: ' + cmd)
        }
      }
    }
  }

  function step([time, x, y, down]) {
    ms = time
    for (const [key, timer] of Array.from(timers)) {
      if (timer.next > ms || !timers.has(key)) continue
      if (timer.repeat) timer.next += timer.repeat
      else timers.delete(key)
      timer.fn(...timer.args)
    }
    if (ball === 'listening') {
      const sample = 0.15 + 0.8 * Math.abs(Math.sin(ms / 133) * Math.cos(ms / 222))
      events.get('level')({ payload: sample })
    }
    for (const [key, callback] of Array.from(frames)) {
      if (frames.delete(key)) callback(ms)
    }
    for (const anim of document.getAnimations()) {
      if (!animations.has(anim)) {
        if (anim.playState === 'paused' || anim.playState === 'finished') continue
        animations.set(anim, ms)
        anim.pause()
      }
      const elapsed = ms - animations.get(anim)
      if (elapsed < anim.effect.getComputedTiming().endTime) anim.currentTime = elapsed
      else if (anim.playState !== 'finished') anim.finish()
    }

    if (down && !press) clickAt = ms
    press = down
    if (!cursor.isConnected) document.body.append(point, cursor)
    const age = Math.min(1, (ms - clickAt) / 360)
    const at = 'translate(' + x + 'px,' + y + 'px)'
    point.style.transform = at + ' scale(' + (0.2 + age * 0.8) + ')'
    point.style.opacity = String(1 - age)
    cursor.style.transform = at + (press ? ' scale(0.86)' : '')
  }

  if (location.pathname === '/capsule.html') previewDesktop()
  window.preview = { step, previewDesktop, changeBall, quiet: () => { quietSince = ms } }
})()
