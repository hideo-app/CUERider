import type { FxSlot } from '../types'
import { WebFxChain } from './fxWorklet'
import { dbToGain } from '../utils/format'
import { MediaVoice, type VoiceOptions } from './mediaVoice'
import { BufferVoice } from './bufferVoice'
import { nativeAudio } from './nativeAudio'
import type { BusId } from '../types'
import { t } from '../i18n'

export type SinkContext = AudioContext & { setSinkId?: (id: string) => Promise<void> }

/** the show's buses plus the preview (audition) output */
export type EngineBusId = BusId | 'audition'

// ---------- preloaded media elements (standby cue) ----------
/** url → element with that file set and its metadata loaded, not yet routed */
const ready = new Map<string, HTMLAudioElement>()
const READY_MAX = 6

function unload(el: HTMLAudioElement) {
  el.removeAttribute('src')
  el.load()
}

/** opens the file now so a later start finds it ready (seeked to `startAt`) */
export function preloadAudio(url: string, startAt = 0) {
  if (!url || ready.has(url)) return
  if (ready.size >= READY_MAX) {
    const [oldUrl, oldEl] = ready.entries().next().value!
    ready.delete(oldUrl)
    unload(oldEl)
  }
  const el = new Audio()
  el.crossOrigin = 'anonymous'
  el.preload = 'auto'
  el.addEventListener('loadedmetadata', () => startAt > 0 && (el.currentTime = startAt), { once: true })
  el.addEventListener('error', () => ready.get(url) === el && ready.delete(url), { once: true })
  el.src = url
  ready.set(url, el)
}

/** drops preloaded files no longer needed */
export function keepPreloaded(urls: Set<string>) {
  for (const [url, el] of ready)
    if (!urls.has(url)) {
      ready.delete(url)
      unload(el)
    }
}

/** a preloaded element for this file, handed over once */
function takePreloaded(url: string): HTMLAudioElement | undefined {
  const el = ready.get(url)
  if (el) ready.delete(url)
  return el
}

export function preloadedCount(): number {
  return ready.size
}

/**
 * One audio bus = its own AudioContext, so it can be routed to its own output device.
 * voices → bus input → built-in effects → bus gain → destination (+ splitter/analysers
 * for the meter)
 */
export class AudioBus {
  readonly ctx: SinkContext
  /** where the voices go */
  readonly input: GainNode
  readonly gain: GainNode
  private fx: WebFxChain
  private analysers: AnalyserNode[] = []
  private buf = new Float32Array(1024)
  private deviceId = ''

  constructor() {
    this.ctx = new AudioContext({ latencyHint: 'interactive' }) as SinkContext
    this.gain = this.ctx.createGain()
    this.input = this.ctx.createGain()
    this.fx = new WebFxChain(this.ctx, this.input, this.gain, [])
    const splitter = this.ctx.createChannelSplitter(2)
    this.gain.connect(this.ctx.destination)
    this.gain.connect(splitter)
    for (let i = 0; i < 2; i++) {
      const a = this.ctx.createAnalyser()
      a.fftSize = 1024
      splitter.connect(a, i)
      this.analysers.push(a)
    }
  }

  async unlock() {
    if (this.ctx.state === 'suspended') await this.ctx.resume()
  }

  /** the bus's effects (built-in ones: CLAP plugins only in the desktop engine) */
  setEffects(list: FxSlot[] | undefined) {
    this.fx.set(list)
  }

  /** a Fade cue on the bus's effects */
  fadeFx(list: { slot: string; param: string; value: number }[], seconds: number, curve: string, intensity: number) {
    this.fx.fade(list, seconds, curve, intensity)
  }

  /** gain reduction per effect since the last read (meters) */
  fxGr(): number[] {
    return this.fx.takeGr()
  }

  setVolume(db: number) {
    const now = this.ctx.currentTime
    this.gain.gain.cancelScheduledValues(now)
    this.gain.gain.setTargetAtTime(dbToGain(db), now, 0.02)
  }

  /** peak level per channel, linear 0..1 */
  peaks(): [number, number] {
    const out: [number, number] = [0, 0]
    this.analysers.forEach((a, i) => {
      a.getFloatTimeDomainData(this.buf)
      let p = 0
      for (let j = 0; j < this.buf.length; j++) {
        const v = Math.abs(this.buf[j])
        if (v > p) p = v
      }
      out[i] = p
    })
    return out
  }

  async setDevice(deviceId: string): Promise<boolean> {
    if (!this.ctx.setSinkId || deviceId === this.deviceId) return true
    try {
      await this.ctx.setSinkId(deviceId || '')
      this.deviceId = deviceId
      return true
    } catch (e) {
      console.warn('setSinkId failed', e)
      return false
    }
  }

  createVoice(opts: VoiceOptions): MediaVoice {
    return new MediaVoice(this.ctx, this.input, takePreloaded(opts.url) ?? new Audio(), opts)
  }

  /** sample-accurate engine for loops / slices */
  createBufferVoice(opts: VoiceOptions): BufferVoice {
    return new BufferVoice(this.ctx, this.input, opts)
  }
}

class AudioEngine {
  /** created on first use: an unused bus does not hold an AudioContext open */
  private buses = new Map<EngineBusId, AudioBus>()
  /** applies the current volume / device to a bus when it is created */
  onCreate?: (id: EngineBusId, bus: AudioBus) => void

  bus(id: EngineBusId): AudioBus {
    let b = this.buses.get(id)
    if (!b) {
      this.buses.set(id, (b = new AudioBus()))
      this.onCreate?.(id, b)
      void b.unlock()
    }
    return b
  }

  /** the bus if it was already created */
  existing(id: EngineBusId): AudioBus | undefined {
    return this.buses.get(id)
  }

  /** peaks without creating the bus (meters of unused buses stay at 0), Web Audio and native engine together */
  peaks(id: EngineBusId): number[] {
    const web = this.buses.get(id)?.peaks() ?? [0, 0]
    if (!nativeAudio().available) return web
    // the native engine meters every output of the bus's patch; Web Audio, the first two
    const nat = nativeAudio().peaks(id)
    return Array.from({ length: Math.max(2, nat.length) }, (_, i) => Math.max(web[i] ?? 0, nat[i] ?? 0))
  }

  async unlock() {
    await Promise.all([...this.buses.values()].map((b) => b.unlock()))
  }

  get supportsDeviceSelection(): boolean {
    return 'setSinkId' in AudioContext.prototype
  }
}

let engine: AudioEngine | null = null
export function audioEngine(): AudioEngine {
  if (!engine) engine = new AudioEngine()
  return engine
}

export interface OutputDevice {
  id: string
  label: string
}

export interface OutputDeviceList {
  devices: OutputDevice[]
  /** name of the current system default output, if the browser exposes it */
  systemDefault: string
}

let labelsUnlocked = false

async function enumerateOutputs(): Promise<MediaDeviceInfo[]> {
  const all = await navigator.mediaDevices.enumerateDevices()
  return all.filter((d) => d.kind === 'audiooutput')
}

/**
 * Lists audio outputs with their names. Browsers only expose names after a media
 * permission grant: we open (and immediately close) a mic stream once to unlock them.
 * In the desktop app the permission is granted silently by the Rust side, so no prompt.
 */
export async function listOutputDevices(): Promise<OutputDeviceList> {
  if (!navigator.mediaDevices?.enumerateDevices) return { devices: [], systemDefault: '' }
  let outs = await enumerateOutputs()
  if (!labelsUnlocked && outs.some((d) => !d.label)) {
    labelsUnlocked = true
    try {
      const stream = await navigator.mediaDevices.getUserMedia({ audio: true })
      stream.getTracks().forEach((t) => t.stop())
      outs = await enumerateOutputs()
    } catch {
      /* denied: we'll show generic names */
    }
  }
  const def = outs.find((d) => d.deviceId === 'default')
  const systemDefault = def?.label.replace(/^(Default|Predefinito|Predefinita|Standard)\s*-\s*/i, '') ?? ''
  const devices = outs
    .filter((d) => d.deviceId && d.deviceId !== 'default' && d.deviceId !== 'communications')
    .map((d, i) => ({ id: d.deviceId, label: d.label || t('device.generic', { n: i + 1 }) }))
  return { devices, systemDefault }
}

export function onDeviceChange(cb: () => void): () => void {
  navigator.mediaDevices?.addEventListener('devicechange', cb)
  return () => navigator.mediaDevices?.removeEventListener('devicechange', cb)
}

/** short two-note chime on a given output, to identify it */
export async function playTestTone(deviceId: string): Promise<void> {
  const ctx = new AudioContext() as SinkContext
  try {
    if (deviceId && ctx.setSinkId) await ctx.setSinkId(deviceId)
    const t0 = ctx.currentTime + 0.05
    for (const [i, f] of [880, 1320].entries()) {
      const osc = ctx.createOscillator()
      const g = ctx.createGain()
      osc.frequency.value = f
      const t = t0 + i * 0.18
      g.gain.setValueAtTime(0, t)
      g.gain.linearRampToValueAtTime(0.25, t + 0.01)
      g.gain.exponentialRampToValueAtTime(0.001, t + 0.35)
      osc.connect(g).connect(ctx.destination)
      osc.start(t)
      osc.stop(t + 0.4)
    }
    await new Promise((r) => setTimeout(r, 700))
  } finally {
    ctx.close()
  }
}

/** Read the duration of a media file (seconds) */
export function probeDuration(url: string, video = false): Promise<number> {
  return new Promise((resolve) => {
    const el = document.createElement(video ? 'video' : 'audio')
    el.preload = 'metadata'
    const done = (d: number) => {
      el.removeAttribute('src')
      el.load()
      resolve(d)
    }
    el.onloadedmetadata = () => done(isFinite(el.duration) ? el.duration : 0)
    el.onerror = () => done(0)
    setTimeout(() => done(0), 8000)
    el.src = url
  })
}
