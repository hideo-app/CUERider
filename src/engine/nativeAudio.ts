/**
 * Native audio engine (Rust, src-tauri/src/audio): audio cues play outside the WebView,
 * with lower and steadier start latency and per-bus routing to output channels.
 * The UI side sends commands and follows the `audio-state` event (~30 per second).
 */
import { reactive } from 'vue'
import { isTauri, tauriInvoke } from '../platform'
import type { FadeSpec, Handle } from './handle'
import type { EngineBusId } from './audioEngine'
import type { VoiceOptions } from './mediaVoice'
import { t } from '../i18n'

export interface NativeDevice {
  id: string
  name: string
  channels: number
  rate: number
  isDefault: boolean
  host: string
}

export interface NativeDeviceStatus {
  device: string
  name: string
  ok: boolean
  error: string
  rate: number
  channels: number
  bufferFrames: number
  latencyMs: number
  buses: string[]
}

export interface NativeBusConfig {
  bus: EngineBusId
  device: string
  outStart: number
  mono: boolean
  volumeDb: number
}

export interface NativeConfig {
  enabled: boolean
  bufferFrames: number
  buses: NativeBusConfig[]
}

export interface PrepareItem {
  bus: EngineBusId
  path: string
  start: number
  end: number
}

interface VoiceSnap {
  id: number
  state: 'waiting' | 'playing' | 'paused' | 'ended'
  elapsed: number
  levelDb: number
  duration: number
  startLatencyMs: number
  error: string | null
}

interface StatePayload {
  voices: VoiceSnap[]
  peaks: Record<string, [number, number]>
}

/** a stored file reference the native engine can open (a path, not a URL) */
export function isLocalPath(file: string): boolean {
  return !!file && !/^(blob:|https?:|data:|asset:)/.test(file)
}

class NativeAudio {
  readonly available = isTauri
  private voices = new Map<number, NativeVoice>()
  private peaksByBus = new Map<string, [number, number]>()
  private peaksAt = 0
  private listening: Promise<void> | null = null
  /** what the UI shows in Settings */
  readonly info = reactive({
    status: [] as NativeDeviceStatus[],
    /** bus → last GO-to-sound time measured by the engine (ms) */
    startLatency: {} as Record<string, number>,
    devices: [] as NativeDevice[],
  })

  listen(): Promise<void> {
    if (!this.listening) {
      this.listening = import('@tauri-apps/api/event').then(async ({ listen }) => {
        await listen<StatePayload>('audio-state', (e) => this.onState(e.payload))
      })
    }
    return this.listening
  }

  private onState(p: StatePayload) {
    const now = performance.now()
    for (const [bus, pk] of Object.entries(p.peaks)) this.peaksByBus.set(bus, pk)
    this.peaksAt = now
    for (const s of p.voices) this.voices.get(s.id)?.update(s, now)
  }

  peaks(bus: EngineBusId): [number, number] {
    if (performance.now() - this.peaksAt > 250) return [0, 0]
    return this.peaksByBus.get(bus) ?? [0, 0]
  }

  register(v: NativeVoice) {
    this.voices.set(v.id, v)
  }

  unregister(v: NativeVoice) {
    this.voices.delete(v.id)
  }

  noteLatency(bus: EngineBusId, ms: number) {
    this.info.startLatency[bus] = ms
  }

  async devices(): Promise<NativeDevice[]> {
    const list = await tauriInvoke<NativeDevice[]>('audio_devices')
    this.info.devices = list
    return list
  }

  async configure(config: NativeConfig): Promise<NativeDeviceStatus[]> {
    await this.listen()
    const status = await tauriInvoke<NativeDeviceStatus[]>('audio_configure', { config })
    this.info.status = status
    return status
  }

  async refreshStatus() {
    this.info.status = await tauriInvoke<NativeDeviceStatus[]>('audio_status')
  }

  prepare(items: PrepareItem[]) {
    tauriInvoke('audio_prepare', { items }).catch((e) => console.warn('audio_prepare', e))
  }

  play(req: Record<string, unknown>): Promise<void> {
    return tauriInvoke('audio_play', { req })
  }

  control(id: number, op: Record<string, unknown>) {
    tauriInvoke('audio_control', { id, op }).catch((e) => console.warn('audio_control', e))
  }
}

let instance: NativeAudio | null = null
export function nativeAudio(): NativeAudio {
  if (!instance) instance = new NativeAudio()
  return instance
}

let nextId = 1

/** an audio cue playing in the native engine */
export class NativeVoice implements Handle {
  readonly id = nextId++
  private snap: VoiceSnap | null = null
  private snapAt = 0
  private finished = false
  private _paused = false
  private latencyNoted = false
  onEnded?: () => void
  onError?: (msg: string) => void

  private bus: EngineBusId
  private path: string
  private opts: VoiceOptions
  /** file length known to the show (s), until the engine reports it */
  private fileDuration: number

  constructor(bus: EngineBusId, path: string, opts: VoiceOptions, fileDuration: number) {
    this.bus = bus
    this.path = path
    this.opts = opts
    this.fileDuration = fileDuration
  }

  private get engine() {
    return nativeAudio()
  }

  /** cue length in the file (s) */
  get duration(): number {
    const file = this.snap?.duration || this.fileDuration
    const end = this.opts.endAt > 0 ? (file > 0 ? Math.min(this.opts.endAt, file) : this.opts.endAt) : file
    return Math.max(0, end - this.opts.startAt)
  }

  get elapsed(): number {
    const s = this.snap
    if (!s) return this.opts.offset ?? 0
    // between two reports the position moves on with the clock
    const run = s.state === 'playing' && !this._paused ? Math.min(0.1, (performance.now() - this.snapAt) / 1000) : 0
    const e = s.elapsed + run
    const d = this.duration
    return d > 0 ? Math.min(d, e) : e
  }

  get paused() {
    return this._paused
  }

  get levelDb(): number {
    return this.snap?.levelDb ?? this.opts.volumeDb
  }

  async start(): Promise<void> {
    await this.engine.listen()
    this.engine.register(this)
    try {
      await this.engine.play({
        id: this.id,
        bus: this.bus,
        path: this.path,
        startAt: this.opts.startAt,
        endAt: this.opts.endAt,
        offset: this.opts.offset ?? 0,
        volumeDb: this.opts.volumeDb,
        trimDb: this.opts.trimDb ?? 0,
        pan: this.opts.pan || 0,
        fadeIn: this.opts.fadeIn,
        fadeOut: this.opts.fadeOut,
      })
    } catch (e) {
      this.engine.unregister(this)
      throw new Error(String((e as Error)?.message ?? e) || t('err.playback'))
    }
  }

  /** a state report from the engine */
  update(s: VoiceSnap, now: number) {
    if (this.finished) return
    this.snap = s
    this.snapAt = now
    if (s.startLatencyMs > 0 && !this.latencyNoted) {
      this.latencyNoted = true
      this.engine.noteLatency(this.bus, s.startLatencyMs)
    }
    if (s.error) this.onError?.(s.error.startsWith('unsupported') || s.error.includes('os error') ? t('err.mediaLoad') : s.error)
    if (s.state === 'ended' || s.error) this.finish()
  }

  tick() {
    /* driven by the engine's reports */
  }

  stop(fade: number) {
    if (this.finished) return
    this.engine.control(this.id, { op: 'stop', fade: Math.max(0, fade) })
    // a hard stop ends at once (the engine still ramps the last 5 ms out)
    if (fade <= 0) this.finish()
  }

  pause() {
    if (this.finished || this._paused) return
    this._paused = true
    if (this.snap) this.snap = { ...this.snap, elapsed: this.elapsed }
    this.engine.control(this.id, { op: 'pause' })
  }

  resume() {
    if (this.finished || !this._paused) return
    this._paused = false
    this.snapAt = performance.now()
    this.engine.control(this.id, { op: 'resume' })
  }

  seek(time: number) {
    if (this.finished) return
    const to = Math.max(0, Math.min(time, this.duration > 0 ? this.duration - 0.05 : time))
    if (this.snap) this.snap = { ...this.snap, elapsed: to, state: this._paused ? 'paused' : 'waiting' }
    this.snapAt = performance.now()
    this.engine.control(this.id, { op: 'seek', time: to })
  }

  fade(spec: FadeSpec) {
    if (this.finished) return
    this.engine.control(this.id, {
      op: 'fade',
      spec: {
        duration: spec.duration,
        curve: spec.curve,
        intensity: spec.intensity,
        relative: spec.relative,
        level: spec.level ?? null,
        pan: spec.pan ?? null,
        stopWhenDone: spec.stopWhenDone,
      },
    })
  }

  duck(gain: number, seconds: number) {
    if (this.finished) return
    this.engine.control(this.id, { op: 'duck', gain, seconds })
  }

  private finish() {
    if (this.finished) return
    this.finished = true
    this.engine.unregister(this)
    this.onEnded?.()
  }
}
