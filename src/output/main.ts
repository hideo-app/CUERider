/**
 * Video output, driven by the operator window. Same page, two modes:
 * - window: CueRider's own output window (BroadcastChannel)
 * - obs:    OBS Browser Source at http://127.0.0.1:<port>/obs (WebSocket, `?ws=<port>`)
 * Vanilla TS – no framework needed here.
 */
import { MediaVoice } from '../engine/mediaVoice'
import { VIDEO_CHANNEL, type FromOutput, type ToOutput } from '../engine/videoBridge'
import type { TextStyle, VideoTarget } from '../types'
import { dbToGain, eventToHotkey } from '../utils/format'
import { t } from '../i18n'
import './output.css'

const isTauri = '__TAURI_INTERNALS__' in window
const wsPort = new URLSearchParams(location.search).get('ws')
const target: VideoTarget = wsPort ? 'obs' : 'window'
document.documentElement.dataset.mode = target

// ---------- transport ----------
type Send = (m: FromOutput) => void
let post: Send = () => {}

function handle(m: ToOutput) {
  if ('target' in m && m.target !== target) return
  switch (m.t) {
    case 'ping':
      post({ t: 'ready', target })
      break
    case 'play':
      play(m)
      break
    case 'stop': {
      if (texts.has(m.iid)) {
        hideText(m.iid, m.fade)
        break
      }
      const l = layers.get(m.iid)
      if (l) {
        l.explicitStop = true
        l.voice.stop(m.fade)
      } else post({ t: 'ended', target, iid: m.iid })
      break
    }
    case 'fade':
      layers.get(m.iid)?.voice.fadeTo(m.gain, m.seconds, m.stopWhenDone)
      break
    case 'fadeSpec':
      if (texts.has(m.iid)) {
        if (m.spec.opacity !== undefined) setOpacity(texts.get(m.iid)!, m.spec.opacity, m.spec.duration)
        break
      }
      layers.get(m.iid)?.voice.fade(m.spec)
      break
    case 'text':
      showText(m.iid, m.text, m.style, m.fadeIn, m.opacity)
      break
    case 'devamp': {
      const iid = m.iid
      layers.get(iid)?.voice.devamp(m.mode, () => post({ t: 'sliceEnd', target, iid }))
      break
    }
    case 'duck':
      layers.get(m.iid)?.voice.duck(m.gain, m.seconds)
      break
    case 'pause':
      layers.get(m.iid)?.voice.pause()
      break
    case 'resume':
      layers.get(m.iid)?.voice.resume()
      break
    case 'seek':
      layers.get(m.iid)?.voice.seek(m.time)
      break
    case 'clear':
      texts.forEach((_, iid) => hideText(iid, 0))
      layers.forEach((l) => {
        l.explicitStop = true
        l.voice.stop(0)
      })
      clearHeld()
      break
    case 'identify':
      ident.textContent = `${m.text}\n${target === 'obs' ? 'OBS' : t('output.window')}`
      ident.hidden = false
      setTimeout(() => (ident.hidden = true), 2500)
      break
    case 'bus':
      applyBus(m.sinkId, m.volumeDb)
      break
  }
}

if (target === 'obs') {
  const connect = () => {
    const ws = new WebSocket(`ws://127.0.0.1:${wsPort}/ws`)
    ws.onopen = () => {
      post = (m) => ws.readyState === WebSocket.OPEN && ws.send(JSON.stringify(m))
      post({ t: 'ready', target })
    }
    ws.onmessage = (ev) => {
      try {
        handle(JSON.parse(ev.data))
      } catch {
        /* ignore */
      }
    }
    ws.onclose = () => {
      post = () => {}
      setTimeout(connect, 1500)
    }
  }
  connect()
} else {
  const ch = new BroadcastChannel(VIDEO_CHANNEL)
  post = (m) => ch.postMessage(m)
  ch.onmessage = (ev: MessageEvent<ToOutput>) => handle(ev.data)
}

// ---------- audio ----------
const ctx = new AudioContext() as AudioContext & { setSinkId?: (id: string) => Promise<void> }
const master = ctx.createGain()
master.connect(ctx.destination)
let currentSink = ''

async function applyBus(sinkId: string, volumeDb: number) {
  master.gain.setTargetAtTime(dbToGain(volumeDb), ctx.currentTime, 0.02)
  // in OBS the sound goes to OBS' own mixer: no device routing there
  if (target === 'window' && ctx.setSinkId && sinkId !== currentSink) {
    try {
      await ctx.setSinkId(sinkId)
      currentSink = sinkId
    } catch (e) {
      console.warn('setSinkId failed', e)
    }
  }
}

let toFileUrl: ((p: string) => string) | null = null
if (isTauri) import('@tauri-apps/api/core').then((m) => (toFileUrl = m.convertFileSrc))

function resolveUrl(file: string): string {
  if (/^(blob:|https?:|data:)/.test(file) || file.startsWith('/')) return file
  if (target === 'obs') return `http://127.0.0.1:${wsPort}/media?path=${encodeURIComponent(file)}`
  return toFileUrl ? toFileUrl(file) : file
}

// ---------- text layers (titles / lower thirds) ----------
const texts = new Map<string, HTMLDivElement>()

function setOpacity(el: HTMLElement, value: number, seconds: number) {
  el.style.transition = `opacity ${Math.max(0, seconds)}s ease`
  // next frame so the transition runs from the current value
  requestAnimationFrame(() => (el.style.opacity = String(value)))
}

function showText(iid: string, text: string, st: TextStyle, fadeIn: number, opacity: number) {
  hideText(iid, 0)
  const box = document.createElement('div')
  box.className = `text-layer pos-${st.position}`
  box.style.zIndex = String(++z)
  box.style.textAlign = st.align
  box.style.setProperty('--dx', `${st.offsetX}%`)
  box.style.setProperty('--dy', `${st.offsetY}%`)
  const inner = document.createElement('div')
  inner.className = 'text-inner'
  inner.textContent = text
  inner.style.fontFamily = st.font
  inner.style.fontSize = `calc(${st.size} * 100vh / 1080)`
  inner.style.fontWeight = st.bold ? '700' : '400'
  inner.style.fontStyle = st.italic ? 'italic' : 'normal'
  inner.style.color = st.color
  if (st.background) {
    inner.style.background = st.background
    inner.style.padding = `calc(${st.size * 0.3} * 100vh / 1080) calc(${st.size * 0.6} * 100vh / 1080)`
  }
  box.appendChild(inner)
  box.style.opacity = '0'
  stage.appendChild(box)
  texts.set(iid, box)
  setOpacity(box, opacity, fadeIn)
}

function hideText(iid: string, fade: number) {
  const box = texts.get(iid)
  if (!box) return
  texts.delete(iid)
  setOpacity(box, 0, fade)
  setTimeout(() => box.remove(), Math.max(0, fade) * 1000 + 50)
}

// ---------- video layers ----------
const stage = document.getElementById('app')!
let z = 1

interface Layer {
  el: HTMLVideoElement
  voice: MediaVoice
  explicitStop: boolean
  ended: boolean
}
const layers = new Map<string, Layer>()
const held: HTMLVideoElement[] = []

const overlay = document.createElement('div')
overlay.className = 'overlay'
overlay.textContent = t('output.enableAudio')
overlay.hidden = true
document.body.appendChild(overlay)
overlay.onclick = () => {
  ctx.resume()
  layers.forEach((l) => (l.el.muted = false))
  overlay.hidden = true
}

const ident = document.createElement('div')
ident.className = 'ident'
ident.hidden = true
document.body.appendChild(ident)

function clearHeld() {
  held.splice(0).forEach((el) => {
    el.removeAttribute('src')
    el.load()
    el.remove()
  })
}

function removeLayer(iid: string) {
  const l = layers.get(iid)
  if (!l) return
  layers.delete(iid)
  l.el.remove()
}

async function play(m: Extract<ToOutput, { t: 'play' }>) {
  const el = document.createElement('video')
  el.className = 'layer'
  el.style.objectFit = m.fit
  el.style.zIndex = String(++z)
  el.style.opacity = String(m.opacity ?? 1)
  el.playsInline = true
  stage.appendChild(el)
  const voice = new MediaVoice(ctx, master, el, { ...m.opts, url: resolveUrl(m.file) })
  voice.unloadOnEnd = !m.holdLastFrame
  voice.opacity = m.opacity ?? 1
  voice.onOpacity = (value, seconds) => {
    el.style.transition = `opacity ${Math.max(0, seconds)}s linear`
    el.style.opacity = String(value)
  }
  const layer: Layer = { el, voice, explicitStop: false, ended: false }
  layers.set(m.iid, layer)
  voice.onError = (msg) => post({ t: 'error', target, iid: m.iid, message: msg })
  voice.onEnded = () => {
    layer.ended = true
    post({ t: 'ended', target, iid: m.iid })
    layers.delete(m.iid)
    if (m.holdLastFrame && !layer.explicitStop) {
      clearHeld()
      held.push(el)
    } else {
      el.removeAttribute('src')
      el.load()
      el.remove()
    }
  }
  try {
    await voice.start()
    // a new video replaces any frame being held
    clearHeld()
  } catch (e) {
    if ((e as DOMException).name === 'NotAllowedError') {
      el.muted = true
      overlay.hidden = false
      await el.play().catch(() => {})
    } else {
      post({ t: 'error', target, iid: m.iid, message: String((e as Error).message ?? e) })
      removeLayer(m.iid)
      post({ t: 'ended', target, iid: m.iid })
    }
  }
}

setInterval(() => {
  layers.forEach((l, iid) => {
    if (l.ended) return
    l.voice.tick()
    post({ t: 'status', target, iid, elapsed: l.voice.elapsed, duration: l.voice.duration })
  })
}, 200)

// ---------- window-only behaviour ----------
if (target === 'window') {
  // F / double-click = fullscreen; everything else is forwarded to the operator window
  const toggleFullscreen = async () => {
    if (isTauri) {
      const { getCurrentWindow } = await import('@tauri-apps/api/window')
      const w = getCurrentWindow()
      await w.setFullscreen(!(await w.isFullscreen()))
    } else if (document.fullscreenElement) document.exitFullscreen()
    else document.documentElement.requestFullscreen()
  }

  window.addEventListener('keydown', (e) => {
    if (e.code === 'KeyF' && !e.ctrlKey) {
      toggleFullscreen()
      return
    }
    const hk = eventToHotkey(e)
    if (hk) {
      e.preventDefault()
      post({ t: 'key', hotkey: hk })
    }
  })
  window.addEventListener('dblclick', toggleFullscreen)

  if (isTauri) {
    // closing the output only hides it, so it can be reopened with the same browser settings
    import('@tauri-apps/api/window').then(({ getCurrentWindow }) => {
      const w = getCurrentWindow()
      w.onCloseRequested(async (ev) => {
        ev.preventDefault()
        layers.forEach((l) => l.voice.stop(0))
        clearHeld()
        post({ t: 'closed', target })
        await w.setFullscreen(false)
        await w.hide()
      })
    })
  }
}

window.addEventListener('beforeunload', () => post({ t: 'closed', target }))
post({ t: 'ready', target })
