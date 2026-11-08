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
import { buildSegments, SegmentPlan } from './segments'
import { cueGains, fadeGains } from '../model/matrix'
import { fx } from './effects'
import type { FxSlot, PatchRoute } from '../types'

export interface NativeDevice {
  id: string
  name: string
  channels: number
  rate: number
  isDefault: boolean
  host: string
  /** a capture device (audio inputs); ASIO drivers are listed both ways */
  input?: boolean
}

/** an audio input as the engine opens it */
export interface NativeInputConfig {
  id: string
  device: string
  channels: number[]
}

/** an audio input's state (Settings) */
export interface NativeInputStatus {
  id: string
  device: string
  /** "WASAPI", "ASIO", "DAW" */
  host: string
  ok: boolean
  /** sound is arriving */
  active: boolean
  error: string
  rate: number
  deviceChannels: number
  /** DAW: the track's name */
  name: string
}

export interface NativeDeviceList {
  /** ASIO drivers are listed by name only (channels / rate 0 until the driver is in use) */
  devices: NativeDevice[]
  /** this build can use ASIO drivers */
  asioAvailable: boolean
}

export function isAsioDevice(d: Pick<NativeDevice, 'host'>): boolean {
  return d.host.toLowerCase() === 'asio'
}

export interface NativeDeviceStatus {
  /** the id the buses ask for ('' = system default) */
  device: string
  name: string
  /** "WASAPI" / "ASIO" */
  host: string
  ok: boolean
  error: string
  rate: number
  channels: number
  /** frames per block in use, and the size asked for (0 = driver default) */
  bufferFrames: number
  askedFrames: number
  /** sample rate asked for (0 = driver default) */
  askedRate: number
  latencyMs: number
  buses: string[]
}

export interface NativeBusConfig {
  bus: EngineBusId
  device: string
  /** outputs of the cues on the bus (its audio patch) */
  outputs: number
  /** cue output → device channel crosspoints */
  routes: PatchRoute[]
  volumeDb: number
}

export interface NativeConfig {
  enabled: boolean
  /** ASIO device id → frames per block (missing = driver default) */
  buffers: Record<string, number>
  /** ASIO device id → sample rate (missing = driver default) */
  rates: Record<string, number>
  buses: NativeBusConfig[]
  inputs: NativeInputConfig[]
  /** buses on one device wait for the slowest one's effects */
  alignBuses: boolean
}

/** a cue's range and loops, as the engine plans them (see src-tauri/src/audio/plan.rs) */
export interface PlanSpec {
  startAt: number
  endAt: number
  slices: { time: number; playCount: number }[]
  firstSlicePlayCount: number
  playCount: number
}

export function planOf(o: Pick<VoiceOptions, 'startAt' | 'endAt' | 'slices' | 'firstSlicePlayCount' | 'playCount'>): PlanSpec {
  // slices in time order: the engines cut the range at them in that order (while a marker is
  // dragged past another, the cue's own list is not sorted yet)
  const slices = (o.slices ?? []).map((s) => ({ time: s.time, playCount: s.playCount })).sort((a, b) => a.time - b.time)
  return { startAt: o.startAt, endAt: o.endAt, slices, firstSlicePlayCount: o.firstSlicePlayCount ?? 1, playCount: o.playCount }
}

export interface PrepareItem {
  bus: EngineBusId
  path: string
  plan: PlanSpec
  /** the file's channels if known (0 = not known) */
  channels: number
  /** the cue's effects (plugins are started ahead too) */
  effects?: FxSlot[]
  fxOwner?: string
}

interface VoiceSnap {
  id: number
  state: 'waiting' | 'playing' | 'paused' | 'ended'
  elapsed: number
  levelDb: number
  duration: number
  /** loops forever until a devamp */
  infinite: boolean
  /** devamps that have taken effect */
  splices: number
  /** seeks the engine has taken in */
  seeks: number
  startLatencyMs: number
  error: string | null
}

interface StatePayload {
  voices: VoiceSnap[]
  /** per bus, one peak per cue output */
  peaks: Record<string, number[]>
  /** per audio input, its peak */
  inputs?: Record<string, number>
}

/** a stored file reference the native engine can open (a path, not a URL) */
export function isLocalPath(file: string): boolean {
  return !!file && !/^(blob:|https?:|data:|asset:)/.test(file)
}

class NativeAudio {
  readonly available = isTauri
  private voices = new Map<number, NativeVoice>()
  private peaksByBus = new Map<string, number[]>()
  private peaksAt = 0
  private listening: Promise<void> | null = null
  /** what the UI shows in Settings */
  readonly info = reactive({
    status: [] as NativeDeviceStatus[],
    /** bus → last GO-to-sound time measured by the engine (ms) */
    startLatency: {} as Record<string, number>,
    devices: [] as NativeDevice[],
    asioAvailable: false,
  })
  private listing: Promise<NativeDevice[]> | null = null

  listen(): Promise<void> {
    if (!this.listening) {
      this.listening = import('@tauri-apps/api/event').then(async ({ listen }) => {
        await listen<StatePayload>('audio-state', (e) => this.onState(e.payload))
        // after a reload the engine may still play an earlier page's voices: new ids above theirs
        await tauriInvoke<{ maxId: number }>('audio_voices')
          .then((r) => seedVoiceIds(r.maxId))
          .catch(() => {})
      })
    }
    return this.listening
  }

  /**
   * what the engine still plays (it outlives the page: after a reload the new page takes
   * these voices over); new ids start above the ones it has used
   */
  async liveVoices(): Promise<LiveVoice[]> {
    const r = await tauriInvoke<{ voices: LiveVoice[]; maxId: number }>('audio_voices')
    seedVoiceIds(r.maxId)
    return r.voices
  }

  /** stops every voice but those taken over (`keep`); returns how many were stopped */
  reset(keep: number[]): Promise<number> {
    return tauriInvoke<number>('audio_reset', { keep })
  }

  /** audio inputs: open or not, DAW track names (refreshInputs), meters (live) */
  readonly inputs = reactive({ status: [] as NativeInputStatus[], peaks: {} as Record<string, number> })

  async refreshInputs() {
    this.inputs.status = await tauriInvoke<NativeInputStatus[]>('audio_inputs_status').catch(() => this.inputs.status)
  }

  /** a Mic cue: an audio input on a bus */
  async playInput(req: { id: number; bus: EngineBusId; input: string; volumeDb: number; pan: number; fadeIn: number; matrix: unknown; tag: string; effects: FxSlot[]; fxOwner: string }): Promise<void> {
    await this.listen()
    return tauriInvoke('audio_play_input', { req })
  }

  private onState(p: StatePayload) {
    const now = performance.now()
    if (p.inputs) this.inputs.peaks = p.inputs
    for (const [bus, pk] of Object.entries(p.peaks)) this.peaksByBus.set(bus, pk)
    this.peaksAt = now
    for (const s of p.voices) this.voices.get(s.id)?.update(s, now)
  }

  /** one peak per output of the bus */
  peaks(bus: EngineBusId): number[] {
    if (performance.now() - this.peaksAt > 250) return []
    return this.peaksByBus.get(bus) ?? []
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

  /**
   * Output devices of the native engine (no ASIO driver is loaded to list them).
   * Concurrent calls share one request.
   */
  devices(): Promise<NativeDevice[]> {
    if (this.listing) return this.listing
    const p = (async () => {
      const res = await tauriInvoke<NativeDeviceList>('audio_devices')
      this.info.devices = res.devices
      this.info.asioAvailable = res.asioAvailable
      return res.devices
    })()
    this.listing = p
    p.finally(() => {
      if (this.listing === p) this.listing = null
    }).catch(() => {})
    return p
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

  /** a Timecode cue's LTC on a bus, from a timecode label number */
  async playLtc(req: { id: number; bus: EngineBusId; fps: number; startFrame: number; levelDb: number; tag?: string }): Promise<void> {

    await this.listen()
    return tauriInvoke('audio_play_ltc', { req })
  }

  /** a bus volume as the fader moves (the engine ramps to it in 20 ms) */
  volume(bus: EngineBusId, db: number) {
    tauriInvoke('audio_volume', { bus, db }).catch(() => {
      /* the bus is not in the engine yet: the next configure carries the volume */
    })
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
/** a voice id for the engine (voices and LTC generators share them) */
export function nextVoiceId(): number {
  return nextId++
}
/** new ids start above `used` (the voices an earlier page left in the engine) */
export function seedVoiceIds(used: number) {
  nextId = Math.max(nextId, used + 1)
}

/** a voice still in the engine (`audio_voices`) */
export interface LiveVoice {
  id: number
  /** what the page that started it said it is: `<instance id>` or `<instance id>:sound` */
  tag: string
  bus: string
  path: string
  state: 'playing' | 'paused'
  elapsed: number
  duration: number
}

/** an audio cue playing in the native engine */
export class NativeVoice implements Handle {
  readonly id: number
  /** told to the engine with the voice: the instance it belongs to (see audio_voices) */
  tag = ''
  get clockId() {
    return this.id
  }
  protected snap: VoiceSnap | null = null
  private snapAt = 0
  protected finished = false
  private _paused = false
  private latencyNoted = false
  /** "slice left" callbacks of devamps, fired as the engine reports each splice */
  private devamps: { splices: number; cb?: () => void }[] = []
  private splicesAsked = 0
  /** seeks sent to the engine */
  private seeksAsked = 0
  onEnded?: () => void
  onError?: (msg: string) => void

  protected bus: EngineBusId
  private path: string
  protected opts: VoiceOptions
  /** file length known to the show (s), until the engine reports it */
  private fileDuration: number

  /** `id`: an engine voice already playing (taken over with `attach`) */
  constructor(bus: EngineBusId, path: string, opts: VoiceOptions, fileDuration: number, id?: number) {
    this.id = id ?? nextId++
    this.bus = bus
    this.path = path
    this.opts = opts
    this.fileDuration = fileDuration
  }

  /**
   * takes over a voice an earlier page started (instead of `start`): it keeps playing,
   * this handle follows and controls it
   */
  async attach(live: Pick<LiveVoice, 'state' | 'elapsed'>): Promise<void> {
    await this.engine.listen()
    this.engine.register(this)
    this.latencyNoted = true
    this._paused = live.state === 'paused'
    // until the first report
    this.opts = { ...this.opts, offset: live.elapsed }
    // the engine reports a playing voice ~30 times a second: none at all = it ended meanwhile
    setTimeout(() => {
      if (!this.snap) this.finish()
    }, 2000)
  }

  protected get engine() {
    return nativeAudio()
  }

  private get rate(): number {
    return this.opts.rate && this.opts.rate > 0 ? this.opts.rate : 1
  }

  /** cue length in seconds, 0 = endless loop / unknown (the engine's figure once it has one) */
  get duration(): number {
    const s = this.snap
    if (s && (s.duration > 0 || s.infinite)) return s.duration
    // until then: the same plan worked out here from the show's file length
    const end = this.opts.endAt > 0 ? (this.fileDuration > 0 ? Math.min(this.opts.endAt, this.fileDuration) : this.opts.endAt) : this.fileDuration
    if (end <= 0) return 0
    const plan = new SegmentPlan(buildSegments(this.opts.startAt, end, this.opts.slices ?? [], this.opts.firstSlicePlayCount ?? 1), this.opts.playCount)
    plan.next()
    return plan.totalTime() / this.rate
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
        plan: planOf(this.opts),
        offset: this.opts.offset ?? 0,
        speed: this.rate,
        volumeDb: this.opts.volumeDb,
        trimDb: this.opts.trimDb ?? 0,
        pan: this.opts.pan || 0,
        fadeIn: this.opts.fadeIn,
        fadeOut: this.opts.fadeOut,
        tag: this.tag,
        matrix: this.opts.routing ? cueGains(this.opts.routing, this.opts.routing.outputs) : null,
        channels: this.opts.routing?.fileChannels ?? 0,
        effects: this.opts.effects ?? [],
        fxOwner: this.opts.fxOwner ?? '',
        envelope: this.opts.envelope ?? [],
      })
    } catch (e) {
      this.engine.unregister(this)
      throw new Error(String((e as Error)?.message ?? e) || t('err.playback'))
    }
  }

  /** a state report from the engine */
  update(s: VoiceSnap, now: number) {
    if (this.finished) return
    // a report from before the latest seek still has the old position: keep the target
    // (otherwise the cursor jumps back and forth); only an end or an error counts
    if (s.seeks < this.seeksAsked && s.state !== 'ended' && !s.error) return
    this.snap = s
    this.snapAt = now
    if (s.startLatencyMs > 0 && !this.latencyNoted) {
      this.latencyNoted = true
      this.engine.noteLatency(this.bus, s.startLatencyMs)
    }
    while (this.devamps.length && s.splices >= this.devamps[0].splices) this.devamps.shift()!.cb?.()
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
    this.seeksAsked++
    this.engine.control(this.id, { op: 'seek', time: to })
  }

  fade(spec: FadeSpec) {
    if (this.finished) return
    // the engine takes an absolute speed
    const rate = spec.rate !== undefined ? Math.max(0.03, Math.min(33, spec.relative ? this.rate * spec.rate : spec.rate)) : undefined
    if (rate !== undefined) this.opts = { ...this.opts, rate }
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
        rate: rate ?? null,
        ride: !!spec.ride,
      },
      matrix: spec.matrix && this.opts.routing ? fadeGains(this.opts.routing, spec.matrix) : null,
      fx: (spec.fx ?? []).map((f) => ({ slot: f.slot, key: f.param, to: f.value, from: this.fxFrom(f.slot, f.param) })),
    })
  }

  /** where a plugin's parameter is now (the engine knows the built-ins' itself) */
  private fxFrom(slot: string, param: string): number | null {
    const s = this.opts.effects?.find((x) => x.id === slot)
    if (!s || s.kind !== 'clap') return null
    const v = s.params[param]
    if (typeof v === 'number') return v
    const info = fx.info[this.opts.fxOwner ?? '']?.[slot]?.params.find((p) => String(p.id) === param)
    return info ? info.value : null
  }


  /** leave the current loop at the end of the pass being heard */
  devamp(mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    if (this.finished) return
    // a second devamp before the first took effect replaces it
    if (this.devamps.length && (this.snap?.splices ?? 0) < this.splicesAsked) {
      const prev = this.devamps.pop()!
      this.devamps.push({ splices: this.splicesAsked, cb: onSliceEnd ?? prev.cb })
    } else {
      this.splicesAsked = (this.snap?.splices ?? 0) + 1
      this.devamps.push({ splices: this.splicesAsked, cb: onSliceEnd })
    }
    this.engine.control(this.id, { op: 'devamp', whole: mode === 'cue' })
  }

  replan(plan: PlanSpec) {
    if (this.finished) return
    this.engine.control(this.id, { op: 'replan', spec: plan })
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

/**
 * Mic cue: an audio input on a bus, in the engine like an audio voice (fades, pause,
 * matrix, ducking, taken over after a reload). It runs until stopped, or `length` seconds
 * (fading out over its last `fadeOut`).
 */
export class InputVoice extends NativeVoice {
  private input: string
  private length: number
  private endFade: number
  private ending = false

  constructor(bus: EngineBusId, input: string, opts: VoiceOptions, length: number, endFade: number, id?: number) {
    super(bus, '', opts, 0, id)
    this.input = input
    this.length = Math.max(0, length)
    this.endFade = Math.max(0, endFade)
  }

  override get duration(): number {
    return this.length
  }

  override async start(): Promise<void> {
    await this.engine.listen()
    this.engine.register(this)
    try {
      await this.engine.playInput({
        id: this.id,
        bus: this.bus,
        input: this.input,
        volumeDb: this.opts.volumeDb,
        pan: this.opts.pan || 0,
        fadeIn: this.opts.fadeIn,
        matrix: this.opts.routing ? cueGains(this.opts.routing, this.opts.routing.outputs) : null,
        tag: this.tag,
        effects: this.opts.effects ?? [],
        fxOwner: this.opts.fxOwner ?? '',
      })
    } catch (e) {
      this.engine.unregister(this)
      throw new Error(String((e as Error)?.message ?? e) || t('err.playback'))
    }
  }

  override tick() {
    if (this.length > 0 && !this.ending && !this.finished && this.elapsed >= this.length - this.endFade) {
      this.ending = true
      this.stop(this.endFade)
    }
  }
}
