/**
 * Video output, driven by the operator window. Same page, two modes:
 * - window: the output pop-up of the browser build (BroadcastChannel); the desktop app
 *           has a native output window instead (src-tauri/src/video)
 * - web:    a web output in any browser, http://127.0.0.1:<port>/out/<id>
 *           (WebSocket, `?ws=<port>&out=<id>`): an OBS Browser Source, a second PC…
 * Vanilla TS – no framework needed here.
 */
import { MediaVoice } from '../engine/mediaVoice'
import type { SinkContext } from '../engine/audioEngine'
import { VIDEO_CHANNEL, type BusOutputs, type FromOutput, type ToOutput, type VideoAudio } from '../engine/videoBridge'
import type { BusId, TextStyle, VideoTarget } from '../types'
import { dbToGain, eventToHotkey } from '../utils/format'
import { t } from '../i18n'
import { ensurePlatformReady, mediaUrl } from '../platform'
import './output.css'
import { startBusAudio } from './busAudio'
import { fadeGeometry, geometryOf, type Geometry } from '../model/geometry'
import { cssEasing } from '../engine/curves'

const params = new URLSearchParams(location.search)
const wsPort = params.get('ws')
/** a web output answers to its own id ('obs' = the first output of older shows) */
const target: VideoTarget = wsPort ? params.get('out') || 'obs' : 'window'
document.documentElement.dataset.mode = wsPort ? 'web' : 'window'

// ---------- transport ----------
type Send = (m: FromOutput) => void
let post: Send = () => {}

/** tell the operator window this output can play */
async function announce() {
  post({ t: 'ready', target, playing: [...layers.keys(), ...texts.keys()] })
}

function handle(m: ToOutput) {
  if ('target' in m && m.target !== target) return
  switch (m.t) {
    case 'ping':
      void announce()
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
    case 'fadeSpec': {
      const box = texts.get(m.iid)
      if (box) {
        const easing = m.spec.curve ? cssEasing(m.spec.curve, m.spec.intensity) : 'ease'
        if (m.spec.opacity !== undefined) setOpacity(box, m.spec.opacity, m.spec.duration, m.spec.curve ? cssEasing(m.spec.curve, m.spec.intensity, m.spec.opacity > Number(box.style.opacity || 0)) : 'ease')
        if (m.spec.geometry) {
          const g = fadeGeometry(textGeo.get(m.iid) ?? geometryOf(undefined), m.spec.geometry, m.spec.relative)
          if (g.layer !== textGeo.get(m.iid)?.layer) box.style.zIndex = zOf(g)
          textGeo.set(m.iid, g)
          applyGeometry(box, g, m.spec.duration, easing, false)
        }
        break
      }
      const l = layers.get(m.iid)
      if (!l) break
      l.voice.fade(m.spec)
      if (m.spec.geometry) {
        const before = l.geo.layer
        l.geo = fadeGeometry(l.geo, m.spec.geometry, m.spec.relative)
        if (l.geo.layer !== before) l.el.style.zIndex = zOf(l.geo)
        applyGeometry(l.el, l.geo, m.spec.duration, cssEasing(m.spec.curve, m.spec.intensity), true)
      }
      break
    }
    case 'text':
      showText(m.iid, m.text, m.style, m.fadeIn, m.opacity, geometryOf(m.geometry))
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
      ident.textContent = `${m.text}\n${m.names?.[target] ?? (target === 'window' ? t('output.window') : target)}`
      ident.hidden = false
      setTimeout(() => (ident.hidden = true), 2500)
      break
    case 'buses':
      applyBuses(m.buses)
      break
  }
}

// media paths must be convertible before the first 'play' can arrive
await ensurePlatformReady()

if (wsPort) {
  // opened in a normal browser (not inside OBS): the page is transparent by design,
  // so show a small connection badge instead of an apparently broken white page
  const badge = 'obsstudio' in window ? null : document.createElement('div')
  if (badge) {
    badge.className = 'obs-badge'
    document.body.appendChild(badge)
  }
  const setStatus = (connected: boolean) => {
    if (!badge) return
    badge.classList.toggle('on', connected)
    badge.textContent = `${t('output.webBadge', { id: target })} · ${t(connected ? 'output.obsConnected' : 'output.obsWaiting')}`
  }
  setStatus(false)
  const connect = () => {
    const ws = new WebSocket(`ws://127.0.0.1:${wsPort}/ws`)
    ws.onopen = () => {
      post = (m) => ws.readyState === WebSocket.OPEN && ws.send(JSON.stringify(m))
      void announce()
      setStatus(true)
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
      setStatus(false)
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
// one AudioContext per bus in use (each on that bus's device, at its volume);
// 'embed' = default output at unity gain (in OBS: OBS' own mixer)
interface AudioOut {
  ctx: SinkContext
  master: GainNode
  sink: string
}
const outs = new Map<BusId | 'embed', AudioOut>()
let buses: BusOutputs = {}

function audioOut(key: VideoAudio): AudioOut {
  const k = key === 'none' ? 'embed' : key
  let o = outs.get(k)
  if (!o) {
    const ctx = new AudioContext() as SinkContext
    const master = ctx.createGain()
    master.connect(ctx.destination)
    o = { ctx, master, sink: '' }
    outs.set(k, o)
    if (k !== 'embed') void applyOut(k, o)
    void ctx.resume().catch(() => {})
  }
  return o
}

async function applyOut(id: BusId, o: AudioOut) {
  const b = buses[id]
  if (!b) return
  o.master.gain.setTargetAtTime(dbToGain(b.volumeDb), o.ctx.currentTime, 0.02)
  // device routing only in CueRider's own window: OBS has its own mixer
  if (target === 'window' && o.ctx.setSinkId && b.sinkId !== o.sink) {
    try {
      await o.ctx.setSinkId(b.sinkId)
      o.sink = b.sinkId
    } catch (e) {
      console.warn('setSinkId failed', e)
    }
  }
}

function applyBuses(b: BusOutputs) {
  buses = b
  outs.forEach((o, k) => k !== 'embed' && void applyOut(k, o))
}

function resolveUrl(file: string): string {
  if (target === 'window') return mediaUrl(file)
  if (/^(blob:|https?:|data:)/.test(file)) return file
  return `http://127.0.0.1:${wsPort}/media?path=${encodeURIComponent(file)}`
}

// ---------- transitions (opacity and geometry fade each on their own) ----------
const transitions = new WeakMap<HTMLElement, Record<string, string>>()

function setTransition(el: HTMLElement, props: string[], seconds: number, timing: string) {
  const t = transitions.get(el) ?? {}
  for (const p of props) t[p] = `${p} ${Math.max(0, seconds)}s ${timing}`
  transitions.set(el, t)
  el.style.transition = Object.values(t).join(', ')
}

// ---------- geometry: position, scale, rotation, crop, layer ----------
/** z-index: the cue's layer first, then the newest above */
function zOf(g: Geometry): string {
  return String((g.layer || 0) * 1_000_000 + ++z)
}

/** where the picture is inside a full-stage video element (object-fit: contain letterboxes it) */
function pictureBox(el: HTMLElement): { x: number; y: number; w: number; h: number } {
  const W = el.clientWidth || innerWidth
  const H = el.clientHeight || innerHeight
  if (el instanceof HTMLVideoElement && el.style.objectFit === 'contain' && el.videoWidth && el.videoHeight) {
    const s = Math.min(W / el.videoWidth, H / el.videoHeight)
    const w = el.videoWidth * s
    const h = el.videoHeight * s
    return { x: (W - w) / 2, y: (H - h) / 2, w, h }
  }
  return { x: 0, y: 0, w: W, h: H }
}

/** puts a layer where its geometry says, moving there in `seconds` */
function applyGeometry(el: HTMLElement, g: Geometry, seconds: number, timing: string, crop: boolean) {
  const props = ['translate', 'rotate', 'scale', ...(crop ? ['clip-path'] : [])]
  setTransition(el, props, seconds, timing)
  const set = () => {
    el.style.translate = `${g.x}vw ${g.y}vh`
    el.style.rotate = `${g.rotation}deg`
    el.style.scale = `${g.scale} ${g.scaleY ?? g.scale}`
    if (crop) {
      const b = pictureBox(el)
      const W = el.clientWidth || innerWidth
      const H = el.clientHeight || innerHeight
      const c = g.crop
      el.style.clipPath = `inset(${b.y + (b.h * c.t) / 100}px ${W - b.x - b.w + (b.w * c.r) / 100}px ${H - b.y - b.h + (b.h * c.b) / 100}px ${b.x + (b.w * c.l) / 100}px)`
    }
  }
  // next frame so a transition runs from where it is
  if (seconds > 0) requestAnimationFrame(set)
  else set()
}

// the crop follows the picture's place in its element (size known later, window resized)
addEventListener('resize', () => layers.forEach((l) => applyGeometry(l.el, l.geo, 0, 'linear', true)))

// ---------- text layers (titles / lower thirds) ----------
const texts = new Map<string, HTMLDivElement>()
const textGeo = new Map<string, Geometry>()

function setOpacity(el: HTMLElement, value: number, seconds: number, easing = 'ease') {
  setTransition(el, ['opacity'], seconds, easing)
  // next frame so the transition runs from the current value
  requestAnimationFrame(() => (el.style.opacity = String(value)))
}

function showText(iid: string, text: string, st: TextStyle, fadeIn: number, opacity: number, geo: Geometry) {
  hideText(iid, 0)
  const box = document.createElement('div')
  box.className = `text-layer pos-${st.position}`
  box.style.zIndex = zOf(geo)
  textGeo.set(iid, geo)
  applyGeometry(box, geo, 0, 'ease', false)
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
  textGeo.delete(iid)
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
  /** position, scale, rotation, crop now */
  geo: Geometry
}
const layers = new Map<string, Layer>()
const held: HTMLVideoElement[] = []

const overlay = document.createElement('div')
overlay.className = 'overlay'
overlay.textContent = t('output.enableAudio')
overlay.hidden = true
document.body.appendChild(overlay)
overlay.onclick = () => {
  outs.forEach((o) => void o.ctx.resume())
  void busCtx?.resume()
  // videos whose sound plays on a bus in the operator window stay muted here
  layers.forEach((l) => (l.el.muted = l.el.dataset.silent === '1'))
  overlay.hidden = true
}

// web output: the sound of the audio buses sent to it ("Web output · …" device)
let busCtx: AudioContext | null = null
if (wsPort)
  void startBusAudio(wsPort, target).then((ctx) => {
    busCtx = ctx
    // a normal browser blocks sound until a click (OBS does not)
    if (ctx && ctx.state === 'suspended') overlay.hidden = false
  })

const ident = document.createElement('div')
ident.className = 'ident'
ident.hidden = true
document.body.appendChild(ident)

/** detach a video element and release its source */
function unloadVideo(el: HTMLVideoElement) {
  el.removeAttribute('src')
  el.load()
  el.remove()
}

function clearHeld() {
  held.splice(0).forEach(unloadVideo)
}

function removeLayer(iid: string) {
  const l = layers.get(iid)
  if (!l) return
  layers.delete(iid)
  unloadVideo(l.el)
}

async function play(m: Extract<ToOutput, { t: 'play' }>) {
  // same iid already on screen (reroute / resync): the new layer replaces it once playing
  const prev = layers.get(m.iid)
  const el = document.createElement('video')
  el.className = 'layer'
  el.style.objectFit = m.fit
  const geo = geometryOf(m.geometry)
  el.style.zIndex = zOf(geo)
  applyGeometry(el, geo, 0, 'linear', true)
  // the crop is placed on the picture once its size is known
  el.addEventListener('loadedmetadata', () => {
    const l = layers.get(m.iid)
    if (l?.el === el) applyGeometry(el, l.geo, 0, 'linear', true)
  })
  // picture fade-in: start transparent, the voice dissolves it in once playing
  el.style.opacity = m.opts.fadePicture && m.opts.fadeIn > 0 ? '0' : String(m.opacity ?? 1)
  el.playsInline = true
  // 'none': the sound is played by the operator window on a bus (OBS video with bus output)
  if (m.audio === 'none') {
    el.muted = true
    el.dataset.silent = '1'
  }
  stage.appendChild(el)
  const out = audioOut(m.audio ?? 'embed')
  const voice = new MediaVoice(out.ctx, out.master, el, { ...m.opts, url: resolveUrl(m.file) })
  voice.unloadOnEnd = !m.holdLastFrame
  voice.opacity = m.opacity ?? 1
  voice.onOpacity = (value, seconds, easing) => {
    setTransition(el, ['opacity'], seconds, easing ?? 'linear')
    el.style.opacity = String(value)
  }
  const layer: Layer = { el, voice, explicitStop: false, geo }
  layers.set(m.iid, layer)
  voice.onError = (msg) => post({ t: 'error', target, iid: m.iid, message: msg })
  voice.onEnded = () => {
    post({ t: 'ended', target, iid: m.iid })
    if (layers.get(m.iid) === layer) layers.delete(m.iid)
    if (m.holdLastFrame && !layer.explicitStop) {
      clearHeld()
      held.push(el)
    } else unloadVideo(el)
  }
  const dropPrev = () => {
    if (!prev) return
    prev.voice.onEnded = undefined
    prev.voice.onError = undefined
    prev.voice.stop(0)
    unloadVideo(prev.el)
  }
  try {
    await voice.start()
    dropPrev()
    // a new video replaces any frame being held
    clearHeld()
  } catch (e) {
    dropPrev()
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
    l.voice.tick()
    // tick() may have ended the voice: no status after 'ended'
    if (layers.get(iid) !== l) return
    post({ t: 'status', target, iid, elapsed: l.voice.elapsed, duration: l.voice.duration })
  })
}, 200)

// ---------- window-only behaviour ----------
if (target === 'window') {
  // F / double-click = fullscreen; everything else is forwarded to the operator window
  const toggleFullscreen = () => {
    if (document.fullscreenElement) document.exitFullscreen()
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
}

window.addEventListener('beforeunload', () => post({ t: 'closed', target }))
void announce()
