import type { FadeSpec, Handle } from './handle'
import type { VoiceOptions } from './mediaVoice'
import type { BusId, TextStyle, VideoFit, VideoTarget } from '../types'
import type { MediaVoice } from './mediaVoice'
import { isTauri, openOutputWindow, tauriInvoke } from '../platform'
import { t } from '../i18n'

export const VIDEO_CHANNEL = 'cuerider-video'

/** shown in errors before the OBS server port is known (default port of obs.rs) */
const OBS_FALLBACK_URL = 'http://127.0.0.1:7531/obs'

/** voice options without the URL: each output resolves the file path its own way */
export type OutputVoiceOptions = Omit<VoiceOptions, 'url'>

type Targeted = { target: VideoTarget; iid: string }

/** where the output page plays a video's sound: a bus (its device), OBS' own mixer, or muted */
export type VideoAudio = BusId | 'embed' | 'none'
export type BusOutputs = Partial<Record<BusId, { sinkId: string; volumeDb: number }>>

export type ToOutput =
  | ({ t: 'play'; file: string; opts: OutputVoiceOptions; fit: VideoFit; holdLastFrame: boolean; opacity: number; audio: VideoAudio } & Targeted)
  | ({ t: 'fadeSpec'; spec: FadeSpec } & Targeted)
  | ({ t: 'devamp'; mode: 'slice' | 'cue' } & Targeted)
  | ({ t: 'duck'; gain: number; seconds: number } & Targeted)
  | ({ t: 'text'; text: string; style: TextStyle; fadeIn: number; opacity: number } & Targeted)
  | ({ t: 'stop'; fade: number } & Targeted)
  | ({ t: 'pause' } & Targeted)
  | ({ t: 'resume' } & Targeted)
  | ({ t: 'seek'; time: number } & Targeted)
  | { t: 'clear' }
  | { t: 'ping' }
  | { t: 'identify'; text: string }
  /** device + volume of every bus, for the sound of videos in the output window */
  | { t: 'buses'; buses: BusOutputs }

export type FromOutput =
  | { t: 'ready'; target: VideoTarget }
  | { t: 'closed'; target: VideoTarget }
  | { t: 'key'; hotkey: string }
  | ({ t: 'status'; elapsed: number; duration: number } & Targeted)
  | ({ t: 'ended' } & Targeted)
  | ({ t: 'sliceEnd' } & Targeted)
  | ({ t: 'error'; message: string } & Targeted)

/**
 * Main-window side of the video outputs:
 * - "window": the CueRider output window, over BroadcastChannel
 * - "obs":    an OBS Browser Source pointing at the local server, over WebSocket
 */
class VideoBridge {
  private ch = new BroadcastChannel(VIDEO_CHANNEL)
  private ws: WebSocket | null = null
  private proxies = new Map<string, VideoProxy>()
  private waiters: Record<VideoTarget, (() => void)[]> = { window: [], obs: [] }
  private lastBuses: ToOutput | null = null
  ready: Record<VideoTarget, boolean> = { window: false, obs: false }
  /** port of the local server for OBS (0 = not available) */
  obsPort = 0
  /** keyboard shortcuts pressed while the output window has focus */
  onKey?: (hotkey: string) => void
  /** connection changes (for the UI) */
  onStatus?: () => void

  constructor() {
    this.ch.onmessage = (ev: MessageEvent<FromOutput>) => this.receive(ev.data)
    this.post({ t: 'ping' })
    if (isTauri) this.connectObs()
  }

  private async connectObs() {
    if (!this.obsPort) {
      try {
        this.obsPort = await tauriInvoke<number>('obs_server_port')
      } catch {
        return
      }
      this.onStatus?.()
      if (!this.obsPort) return
    }
    const ws = new WebSocket(`ws://127.0.0.1:${this.obsPort}/ws`)
    ws.onopen = () => ws.send(JSON.stringify({ t: 'ping' } satisfies ToOutput))
    ws.onmessage = (ev) => {
      try {
        this.receive(JSON.parse(ev.data))
      } catch {
        /* ignore malformed */
      }
    }
    ws.onclose = () => {
      this.ws = null
      if (this.ready.obs) this.outputGone('obs')
      setTimeout(() => this.connectObs(), 2000)
    }
    this.ws = ws
  }

  get obsUrl(): string {
    return this.obsPort ? `http://127.0.0.1:${this.obsPort}/obs` : ''
  }

  private outputGone(target: VideoTarget) {
    this.ready[target] = false
    ;[...this.proxies.values()].filter((p) => p.target === target).forEach((p) => p.remoteEnded())
    this.onStatus?.()
  }

  private receive(m: FromOutput) {
    switch (m.t) {
      case 'ready':
        this.ready[m.target] = true
        this.waiters[m.target].splice(0).forEach((f) => f())
        if (this.lastBuses) this.post(this.lastBuses)
        this.onStatus?.()
        break
      case 'closed':
        this.outputGone(m.target)
        break
      case 'key':
        this.onKey?.(m.hotkey)
        break
      case 'status':
        this.proxy(m)?.update(m.elapsed, m.duration)
        break
      case 'ended':
        this.proxy(m)?.remoteEnded()
        break
      case 'sliceEnd':
        this.proxy(m)?.remoteSliceEnd()
        break
      case 'error':
        this.proxy(m)?.remoteError(m.message)
        break
    }
  }

  private proxy(m: Targeted) {
    const p = this.proxies.get(m.iid)
    return p && p.target === m.target ? p : undefined
  }

  /** send to every output; each one ignores messages for the other target */
  post(m: ToOutput) {
    if (m.t === 'buses') this.lastBuses = m
    // messages often carry Vue reactive proxies (cue.slices, text style, …), which
    // BroadcastChannel cannot structured-clone → send plain JSON data instead
    const json = JSON.stringify(m)
    this.ch.postMessage(JSON.parse(json))
    if (this.ws?.readyState === WebSocket.OPEN) this.ws.send(json)
  }

  /** make sure the output for `target` is listening; resolves false on timeout */
  async ensureOutput(target: VideoTarget): Promise<boolean> {
    // the output window is never opened by a cue: the operator opens it (Output button).
    // A hidden output window does not answer, so it counts as not available.
    if (this.ready[target]) return true
    return new Promise<boolean>((resolve) => {
      const ok = () => {
        clearInterval(iv)
        clearTimeout(to)
        resolve(true)
      }
      this.waiters[target].push(ok)
      const iv = setInterval(() => this.post({ t: 'ping' }), 300)
      const to = setTimeout(
        () => {
          clearInterval(iv)
          this.waiters[target] = this.waiters[target].filter((f) => f !== ok)
          resolve(this.ready[target])
        },
        1500,
      )
    })
  }

  /** like ensureOutput, but throws a user-facing error when the output does not answer */
  async requireOutput(target: VideoTarget): Promise<void> {
    if (await this.ensureOutput(target)) return
    throw new Error(target === 'obs' ? t('err.obsNotConnected', { url: this.obsUrl || OBS_FALLBACK_URL }) : t('err.outputUnavailable'))
  }

  /** show the output window (Output button) and let it announce itself */
  async openWindow() {
    await openOutputWindow()
    this.post({ t: 'ping' })
  }

  register(p: VideoProxy) {
    this.proxies.set(p.iid, p)
  }
  unregister(iid: string) {
    this.proxies.delete(iid)
  }
}

let bridge: VideoBridge | null = null
export function videoBridge(): VideoBridge {
  if (!bridge) bridge = new VideoBridge()
  return bridge
}

/** Main-window stand-in for a video playing in an output (window or OBS) */
export class VideoProxy implements Handle {
  readonly iid: string
  readonly target: VideoTarget
  private file: string
  private opts: OutputVoiceOptions
  private fit: VideoFit
  private hold: boolean
  private opacity: number
  private audio: VideoAudio
  /** OBS video with its sound on a bus: the sound plays here, the OBS video is muted */
  private companion: MediaVoice | null
  private devampCb: (() => void) | null = null
  private _elapsed = 0
  private _duration = 0
  private lastUpdate = 0
  private _paused = false
  private finished = false
  onEnded?: () => void
  onError?: (msg: string) => void

  constructor(
    iid: string,
    target: VideoTarget,
    file: string,
    opts: OutputVoiceOptions,
    fit: VideoFit,
    holdLastFrame: boolean,
    knownDuration: number,
    opacity = 1,
    audio: VideoAudio = 'embed',
    companion: MediaVoice | null = null,
  ) {
    this.iid = iid
    this.audio = companion ? 'none' : audio
    this.companion = companion
    this.target = target
    this.file = file
    this.opts = opts
    this.fit = fit
    this.hold = holdLastFrame
    this.opacity = opacity
    const end = opts.endAt > 0 ? opts.endAt : knownDuration
    this._duration = end > 0 ? end - opts.startAt : 0
  }

  get elapsed() {
    // interpolate between status messages for smooth UI
    if (this._paused || !this.lastUpdate) return this._elapsed
    return this._elapsed + (performance.now() - this.lastUpdate) / 1000
  }
  get duration() {
    return this._duration
  }
  get paused() {
    return this._paused
  }

  private send(m: Record<string, unknown> & { t: string }) {
    videoBridge().post({ ...m, target: this.target, iid: this.iid } as ToOutput)
  }

  update(elapsed: number, duration: number) {
    this._elapsed = elapsed
    if (duration > 0) this._duration = duration
    this.lastUpdate = performance.now()
  }

  async start() {
    const b = videoBridge()
    b.register(this)
    try {
      await b.requireOutput(this.target)
    } catch (e) {
      b.unregister(this.iid)
      throw e
    }
    this.send({ t: 'play', file: this.file, opts: this.opts, fit: this.fit, holdLastFrame: this.hold, opacity: this.opacity, audio: this.audio })
    this.companion?.start().catch((e) => this.onError?.(String((e as Error).message ?? e)))
  }

  get levelDb() {
    return this.companion?.levelDb ?? this.opts.volumeDb
  }

  stop(fade: number) {
    if (this.finished) return
    this.companion?.stop(fade)
    this.send({ t: 'stop', fade })
    // safety: if the output doesn't answer, end locally
    setTimeout(() => this.remoteEnded(), fade * 1000 + 1500)
  }

  fade(spec: FadeSpec) {
    this.send({ t: 'fadeSpec', spec })
    // the companion follows level / pan / rate; opacity is the video's alone
    if (this.companion && (spec.level !== undefined || spec.pan !== undefined || spec.rate !== undefined))
      this.companion.fade({ ...spec, opacity: undefined, stopWhenDone: false })
  }

  devamp(mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    this.devampCb = onSliceEnd ?? null
    this.companion?.devamp(mode)
    this.send({ t: 'devamp', mode })
  }

  duck(gain: number, seconds: number) {
    this.companion?.duck(gain, seconds)
    this.send({ t: 'duck', gain, seconds })
  }

  remoteSliceEnd() {
    const cb = this.devampCb
    this.devampCb = null
    cb?.()
  }

  pause() {
    this._elapsed = this.elapsed
    this._paused = true
    this.companion?.pause()
    this.send({ t: 'pause' })
  }

  resume() {
    this._paused = false
    this.lastUpdate = performance.now()
    this.companion?.resume()
    this.send({ t: 'resume' })
  }

  seek(time: number) {
    this._elapsed = Math.max(0, time)
    this.lastUpdate = performance.now()
    this.companion?.seek(time)
    this.send({ t: 'seek', time })
  }

  tick() {}

  remoteEnded() {
    if (this.finished) return
    this.finished = true
    // the video drives the end: its sound must not outlive it
    if (this.companion) {
      this.companion.onEnded = undefined
      this.companion.stop(0)
    }
    videoBridge().unregister(this.iid)
    this.onEnded?.()
  }

  remoteError(msg: string) {
    this.onError?.(msg)
    this.remoteEnded()
  }
}
