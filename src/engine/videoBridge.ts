import type { PlanSpec } from './nativeAudio'
import { ref } from 'vue'
import { fadeGeometry, geometryOf, setAll, type Geometry } from '../model/geometry'
import type { FadeSpec, Handle } from './handle'
import type { VoiceOptions } from './mediaVoice'
import type { BusId, TextStyle, VideoFit, VideoTarget } from '../types'
import { isTauri, openOutputWindow, tauriInvoke } from '../platform'
import { t } from '../i18n'

export const VIDEO_CHANNEL = 'cuerider-video'

/** the web output server's port before it is known (default port of obs.rs) */
const WEB_FALLBACK_PORT = 7531

/** voice options without the URL: each output resolves the file path its own way */
export type OutputVoiceOptions = Omit<VoiceOptions, 'url'>

type Targeted = { target: VideoTarget; iid: string }

/** where the output page plays a video's sound: a bus (its device), OBS' own mixer, or muted */
export type VideoAudio = BusId | 'embed' | 'none'
export type BusOutputs = Partial<Record<BusId, { sinkId: string; volumeDb: number }>>

export type ToOutput =
  | ({
      t: 'play'
      file: string
      opts: OutputVoiceOptions
      fit: VideoFit
      holdLastFrame: boolean
      opacity: number
      audio: VideoAudio
      /** native output window: follow this native voice's clock (cue seconds + offset) */
      clock?: { id: number; offset: number }
      geometry?: Geometry
    } & Targeted)
  | ({ t: 'fadeSpec'; spec: FadeSpec } & Targeted)
  | ({ t: 'devamp'; mode: 'slice' | 'cue' } & Targeted)
  | ({ t: 'replan'; spec: PlanSpec } & Targeted)
  | ({ t: 'duck'; gain: number; seconds: number } & Targeted)
  | ({ t: 'text'; text: string; style: TextStyle; fadeIn: number; opacity: number; geometry?: Geometry } & Targeted)
  | ({ t: 'image'; file: string; fit: VideoFit; fadeIn: number; opacity: number; geometry?: Geometry } & Targeted)
  | ({ t: 'stop'; fade: number } & Targeted)
  | ({ t: 'pause' } & Targeted)
  | ({ t: 'resume' } & Targeted)
  | ({ t: 'seek'; time: number } & Targeted)
  | { t: 'clear' }
  | { t: 'ping' }
  /** each output shows the show name and its own name for a moment */
  | { t: 'identify'; text: string; names: Record<string, string> }
  /** device + volume of every bus, for the sound of videos in the output window */
  | { t: 'buses'; buses: BusOutputs }

export type FromOutput =
  /** `playing`: iids the output is currently showing (missing ones get re-sent) */
  | { t: 'ready'; target: VideoTarget; playing?: string[] }
  | { t: 'closed'; target: VideoTarget }
  | { t: 'key'; hotkey: string }
  | ({ t: 'status'; elapsed: number; duration: number } & Targeted)
  | ({ t: 'ended' } & Targeted)
  | ({ t: 'sliceEnd' } & Targeted)
  | ({ t: 'error'; message: string } & Targeted)
  /** a native output window: a window ('') or full screen on that screen */
  | { t: 'screen'; target: VideoTarget; screen: string }
  /** an NDI bus: receivers watching, or why it cannot send */
  | { t: 'ndi'; target: VideoTarget; receivers: number; error: string | null }

/** a monitor the output window can fill (desktop app) */
export interface ScreenInfo {
  /** Windows display id ("\.\DISPLAY2") */
  id: string
  name: string
  number: number
  width: number
  height: number
  primary: boolean
}

/**
 * Something shown on an output that survives the OBS page going away: it keeps
 * running here and is re-sent, at its current position, when the page is back.
 */
export interface LinkedOutput {
  readonly iid: string
  readonly target: VideoTarget
  remoteLost(): void
  remoteReady(playing: Set<string>): void
  /** the output could not show it (a picture that does not load) */
  remoteError?(message: string): void
}

/**
 * Main-window side of the video outputs:
 * - "window":   the CueRider output window: native in the app (src-tauri/src/video, Tauri
 *               commands + "video-output" events), the output page over BroadcastChannel
 *               in the browser build
 * - web output: any browser page on the local server (/out/<id>), over WebSocket; every
 *               page gets every message and keeps those for its own id
 */
class VideoBridge {
  private ch: BroadcastChannel | null = isTauri ? null : new BroadcastChannel(VIDEO_CHANNEL)
  private ws: WebSocket | null = null
  private proxies = new Map<string, VideoProxy>()
  private linked = new Map<string, LinkedOutput>()
  private waiters: Record<VideoTarget, (() => void)[]> = {}
  private lastBuses: ToOutput | null = null
  /** outputs that answered (window, web output ids) */
  ready: Record<VideoTarget, boolean> = {}
  /** what each output said it shows (item ids), at its last 'ready' */
  readonly playing: Record<VideoTarget, Set<string>> = {}

  /** asks every output what it shows; answers that come within `ms` */
  async whatIsPlaying(ms = 500): Promise<Record<VideoTarget, Set<string>>> {
    this.post({ t: 'ping' })
    await new Promise((r) => setTimeout(r, ms))
    return { ...this.playing }
  }

  /** an earlier page's items that nobody here took over: off the outputs */
  dropUnknown(keep: Set<string>) {
    for (const [target, ids] of Object.entries(this.playing))
      for (const iid of ids) if (!keep.has(iid) && !this.linked.has(iid)) this.post({ t: 'stop', fade: 0, target, iid } as ToOutput)
  }
  /** port of the local web output server (0 = not available) */
  webPort = 0
  /** keyboard shortcuts pressed while the output window has focus */
  onKey?: (hotkey: string) => void
  /** connection changes (for the UI) */
  onStatus?: () => void
  /** bumped on every connection / window change: the UI watches it */
  readonly version = ref(0)
  /** output windows: closed (missing / null), a window ('') or full screen on that screen */
  windowScreens: Record<VideoTarget, string | null> = {}
  /** NDI buses: receivers, or why they cannot send */
  ndi: Record<VideoTarget, { receivers: number; error: string | null }> = {}
  /** buses the app draws (output windows, NDI): the rest are web outputs */
  private native = new Set<VideoTarget>(['window'])

  /** output windows and NDI buses of the show (set by the transport store) */
  setNative(ids: VideoTarget[]) {
    this.native = new Set(ids)
  }
  isNative(target: VideoTarget): boolean {
    return this.native.has(target)
  }

  /**
   * the output takes what is sent to it now: an open output, or (desktop) a native bus, which
   * keeps playing with its window closed (the Bus preview shows it; opening the window shows
   * it where it is). `ready` stays "the window is open"
   */
  accepts(target: VideoTarget): boolean {
    return !!this.ready[target] || (isTauri && this.native.has(target))
  }

  constructor() {
    if (this.ch) this.ch.onmessage = (ev: MessageEvent<FromOutput>) => this.receive(ev.data)
    if (isTauri) {
      import('@tauri-apps/api/event')
        .then(({ listen }) => listen<FromOutput>('video-output', (e) => this.receive(e.payload)))
        // the outputs outlive the page: after a reload they say what they still show
        // (`playing`), and the new page takes it over (transport resume)
        .then(() => this.post({ t: 'ping' }))
        .catch(() => {})
      this.connectWeb()
    } else this.post({ t: 'ping' })
  }

  private async connectWeb() {
    if (!this.webPort) {
      try {
        this.webPort = await tauriInvoke<number>('obs_server_port')
      } catch {
        return
      }
      this.changed()
      if (!this.webPort) return
    }
    const ws = new WebSocket(`ws://127.0.0.1:${this.webPort}/ws`)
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
      for (const target of Object.keys(this.ready)) if (!this.native.has(target) && this.ready[target]) this.outputGone(target)
      setTimeout(() => this.connectWeb(), 2000)
    }
    this.ws = ws
  }

  /** address of a web output's page ('' in the browser build) */
  webUrl(id: string, port = this.webPort): string {
    return port ? `http://127.0.0.1:${port}/out/${encodeURIComponent(id)}` : ''
  }

  private changed() {
    this.version.value++
    this.onStatus?.()
  }

  private outputGone(target: VideoTarget) {
    this.ready[target] = false
    delete this.windowScreens[target]
    // output window closed / OBS source hidden: the show goes on here and is shown
    // again, at its current position, when the output comes back. A native bus keeps what
    // it plays with its window closed: nothing is lost
    if (!(isTauri && this.native.has(target))) [...this.linked.values()].filter((p) => p.target === target).forEach((p) => p.remoteLost())
    this.changed()
  }

  private receive(m: FromOutput) {
    switch (m.t) {
      case 'ready': {
        this.ready[m.target] = true
        ;(this.waiters[m.target] ?? []).splice(0).forEach((f) => f())
        if (this.lastBuses) this.post(this.lastBuses)
        const playing = new Set(m.playing ?? [])
        this.playing[m.target] = playing
        ;[...this.linked.values()].filter((p) => p.target === m.target).forEach((p) => p.remoteReady(playing))
        this.changed()
        break
      }
      case 'closed':
        this.outputGone(m.target)
        break
      case 'screen':
        this.windowScreens[m.target] = m.screen
        this.changed()
        break
      case 'ndi':
        this.ndi[m.target] = { receivers: m.receivers, error: m.error }
        this.changed()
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
      case 'error': {
        const p = this.proxy(m)
        if (p) p.remoteError(m.message)
        else this.linked.get(m.iid)?.remoteError?.(m.message)
        break
      }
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
    const targeted = 'target' in m
    const native = !targeted || this.native.has(m.target)
    if (this.ch) this.ch.postMessage(JSON.parse(json))
    else if (native && m.t !== 'buses') tauriInvoke('video_post', { msg: JSON.parse(json) }).catch((e) => console.warn('video_post', e))
    if (this.ws?.readyState === WebSocket.OPEN && !(native && targeted)) this.ws.send(json)
  }

  /** make sure the output for `target` is listening; resolves false on timeout */
  async ensureOutput(target: VideoTarget): Promise<boolean> {
    // the output window is never opened by a cue: the operator opens it (Output button).
    // A native bus takes it even while its window is closed; a web output only when open
    if (this.accepts(target)) return true
    return new Promise<boolean>((resolve) => {
      const ok = () => {
        clearInterval(iv)
        clearTimeout(to)
        resolve(true)
      }
      ;(this.waiters[target] ??= []).push(ok)
      const iv = setInterval(() => this.post({ t: 'ping' }), 300)
      const to = setTimeout(
        () => {
          clearInterval(iv)
          this.waiters[target] = (this.waiters[target] ?? []).filter((f) => f !== ok)
          resolve(this.ready[target])
        },
        1500,
      )
    })
  }

  /**
   * show the output window (Output menu) and let it announce itself: '' = a window,
   * else full screen on that screen; an open window just moves
   */
  async openWindow(target: VideoTarget = 'window', screen = '') {
    try {
      await openOutputWindow(target, screen)
    } catch (e) {
      console.warn('output window', e)
    }
    this.post({ t: 'ping' })
  }

  /** close (hide) the output window: the cues go on */
  async closeWindow(target: VideoTarget = 'window') {
    if (isTauri) await tauriInvoke('video_hide', { target }).catch(() => {})
  }

  /** monitors the output window can fill (none in the browser build) */
  async screens(): Promise<ScreenInfo[]> {
    if (!isTauri) return []
    return tauriInvoke<ScreenInfo[]>('video_screens').catch(() => [])
  }

  register(p: VideoProxy) {
    this.proxies.set(p.iid, p)
    this.linked.set(p.iid, p)
  }
  unregister(iid: string) {
    this.proxies.delete(iid)
    this.linked.delete(iid)
  }
  link(p: LinkedOutput) {
    this.linked.set(p.iid, p)
  }
  unlink(iid: string) {
    this.linked.delete(iid)
  }

  /** names of the outputs, for messages (set by the show store) */
  outputName: (target: VideoTarget) => string = (target) => target

  /** notice shown when a cue starts while its output is not there */
  waitingMessage(target: VideoTarget): string {
    if (this.native.has(target)) return t('err.outputWaitingNamed', { name: this.outputName(target) })
    return t('err.webWaiting', { name: this.outputName(target), url: this.webUrl(target) || this.webUrl(target, WEB_FALLBACK_PORT) })
  }
}

let bridge: VideoBridge | null = null
export function videoBridge(): VideoBridge {
  if (!bridge) bridge = new VideoBridge()
  return bridge
}

/** Main-window stand-in for a video playing in an output (window or OBS) */
/** builds the bus voice that plays an OBS video's sound here, from a file position */
export type CompanionFactory = (offset: number, playCount: number) => Handle

/** lip sync: realign the output picture to the sound when they drift apart by this much… */
const RESYNC_DRIFT_S = 0.2
/** …at most this often (a seek is a small visible jump) */
const RESYNC_EVERY_MS = 3000

/** how a playing video stands, kept across a page reload */
export interface VideoLiveState {
  levelDb: number
  opacity: number
  /** where the picture is now (after fades) */
  geometry?: Geometry
  /** seconds of whole passes the output's own count leaves out */
  elapsedBase: number
  /** same for the companion voice */
  companionBase: number
  /** the output was showing it */
  shown: boolean
}

export class VideoProxy implements Handle, LinkedOutput {

  readonly iid: string
  /** can change while playing (reroute) */
  target: VideoTarget
  private file: string
  private opts: OutputVoiceOptions
  private fit: VideoFit
  private hold: boolean
  private opacity: number
  /** position, scale, rotation, crop now (followed through fades, for resends) */
  private geometry: Geometry | undefined
  private audio: VideoAudio
  /** OBS video with its sound on a bus: the sound plays here, the OBS video is muted */
  private companion: Handle | null
  private devampCb: (() => void) | null = null
  private _elapsed = 0
  private _duration = 0
  private lastUpdate = 0
  private _paused = false
  private finished = false
  /** the output is showing it (OBS can come and go; the cue runs on regardless) */
  private connected = false
  private started = false
  /** file length of one pass, for resync offsets */
  private passLen: number
  /** current level (dB), followed through fades, for resync */
  private levelNow: number
  /** total length reported by the output (seconds), 0 = not known yet */
  private remoteDuration = 0
  /** seconds of whole passes skipped by a resync: the output counts from its restart */
  private elapsedBase = 0
  /** same for the companion voice, restarted mid-cue by a reroute */
  private companionBase = 0
  /** the companion is playing: until then (or if it fails) the proxy keeps its own clock */
  private companionLive = false
  /** last time the picture was realigned to the sound (performance.now ms) */
  private lastResync = 0
  onEnded?: () => void
  onError?: (msg: string) => void
  /** non-fatal information for the operator (e.g. OBS not connected yet) */
  onNotice?: (msg: string) => void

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
    companion: Handle | null = null,
    geometry?: Geometry,
  ) {
    this.geometry = geometry ? geometryOf(geometry) : undefined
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
    this.passLen = Math.max(0, end - opts.startAt)
    this.levelNow = opts.volumeDb
    this._elapsed = (opts.offset ?? 0) / this.rate
  }

  private get rate() {
    const r = this.opts.rate ?? 1
    return r > 0 ? r : 1
  }

  get elapsed() {
    // with its sound on a bus here, that voice is the reference clock
    if (this.companion && this.companionLive && !this.finished) return this.companion.elapsed + this.companionBase
    // interpolate between status messages for smooth UI (and while OBS is away)
    if (this._paused || !this.lastUpdate) return this._elapsed
    return this._elapsed + (performance.now() - this.lastUpdate) / 1000
  }
  get duration() {
    return this._duration
  }
  get paused() {
    return this._paused
  }
  get done() {
    return this.finished
  }

  private send(m: Record<string, unknown> & { t: string }, target = this.target) {
    videoBridge().post({ ...m, target, iid: this.iid } as ToOutput)
  }

  /** where to resume from `pos` seconds: file offset in the current pass, passes left, seconds skipped */
  private resumePoint(pos: number) {
    let offset = pos * this.rate
    let playCount = this.opts.playCount
    let base = 0
    if (this.passLen > 0 && playCount !== 1 && offset >= this.passLen) {
      const passes = Math.floor(offset / this.passLen)
      offset -= passes * this.passLen
      if (playCount > 1) playCount = Math.max(1, playCount - passes)
      base = (passes * this.passLen) / this.rate
    }
    return { offset, playCount, base }
  }

  /**
   * Move a playing video to another output and/or sound route, keeping its position:
   * the old output drops it, the new one gets it at the current point.
   */
  reroute(target: VideoTarget, audio: VideoAudio, makeCompanion: CompanionFactory | null) {
    if (this.finished || !this.started) return
    const pos = this.elapsed
    this._elapsed = pos
    this.lastUpdate = performance.now()
    if (this.companion) {
      this.companion.onEnded = undefined
      this.companion.stop(0)
      this.companion = null
      this.companionLive = false
      this.companionBase = 0
    }
    if (makeCompanion) {
      const r = this.resumePoint(pos)
      this.companion = makeCompanion(r.offset, r.playCount)
      this.companionBase = r.base
      this.startCompanion()
    }
    this.audio = this.companion ? 'none' : audio
    const b = videoBridge()
    if (target !== this.target) {
      this.send({ t: 'stop', fade: 0 }, this.target)
      this.target = target
    }
    b.register(this)
    if (b.accepts(target)) this.sendPlay()
    else this.connected = false
    if (!b.ready[target]) this.onNotice?.(b.waitingMessage(target))
  }

  update(elapsed: number, duration: number) {
    this.resyncPicture(elapsed)
    this._elapsed = elapsed + this.elapsedBase
    if (duration > 0 && isFinite(duration)) {
      this._duration = duration + this.elapsedBase
      this.remoteDuration = duration + this.elapsedBase
      // file length unknown here (not probed yet): derive one pass from the output's total
      if (!this.passLen && this.opts.playCount >= 1) this.passLen = (duration * this.rate) / this.opts.playCount
    }
    this.lastUpdate = performance.now()
  }

  /** what a reloaded page needs to take this video over (see `adopt`) */
  liveState(): VideoLiveState {
    return { levelDb: this.levelNow, opacity: this.opacity, geometry: this.geometry, elapsedBase: this.elapsedBase, companionBase: this.companionBase, shown: this.connected }
  }

  /**
   * takes over a video an earlier page started, instead of `start`. `onOutput`: the output
   * still shows it (same iid), so nothing is sent; otherwise it is sent at its position.
   * A companion already playing in the engine (attached) keeps being the clock; one that
   * died with the page (Web Audio) starts again here, made at the right offset by the caller.
   */
  adopt(s: VideoLiveState & { elapsed: number; paused: boolean; onOutput: boolean; companionAttached: boolean }) {
    const b = videoBridge()
    this.started = true
    this._paused = s.paused
    this.levelNow = s.levelDb
    this.opacity = s.opacity
    if (s.geometry) this.geometry = geometryOf(s.geometry)
    this.elapsedBase = s.onOutput ? s.elapsedBase : 0
    this._elapsed = s.elapsed
    this.lastUpdate = performance.now()
    if (this.companion) {
      if (s.companionAttached) {
        this.companionBase = s.companionBase
        this.companionLive = true
      } else this.startCompanion()
    }
    b.register(this)
    if (s.onOutput) this.connected = true
    else if (b.accepts(this.target)) this.sendPlay()
  }

  async start() {
    const b = videoBridge()
    // the cue starts now whether or not its output is there; it shows up (at the
    // current position) as soon as the output window is opened / OBS connects
    this.started = true
    this.lastUpdate = performance.now()
    this.startCompanion()
    const target = this.target
    const ok = await b.ensureOutput(target)
    if (this.finished) return
    b.register(this)
    // rerouted meanwhile: reroute() already took care of it
    if (target !== this.target) return
    if (ok) this.sendPlay()
    // its output is not open: it plays there unseen (native) or waits (web), said once
    if (!b.ready[target]) this.onNotice?.(b.waitingMessage(target))
  }

  private startCompanion() {
    const v = this.companion
    if (!v) return
    this.companionLive = false
    v.start().then(
      () => {
        if (this.companion !== v) return
        // hand the clock over without a jump
        this._elapsed = this.elapsed
        this.lastUpdate = performance.now()
        this.companionLive = true
        if (this._paused) v.pause()
      },
      (e) => {
        if (this.companion !== v) return
        this.companion = null
        this.onError?.(String((e as Error).message ?? e))
      },
    )
  }

  /**
   * The sound plays here (companion) and the picture in the output: if the picture drifts
   * from the sound, move the picture (never the sound, so the audio stays seamless).
   * Single-pass videos only: a seek is a position inside one pass.
   */
  private resyncPicture(pictureElapsed: number) {
    const v = this.companion
    if (!v || !this.companionLive || this._paused || this.finished || !this.connected) return
    // the native output window follows the sound's own clock: nothing to correct
    if (this.clockRef()) return
    if (this.opts.playCount !== 1 || (this.opts.slices?.length ?? 0) > 0) return
    const now = performance.now()
    if (now - this.lastResync < RESYNC_EVERY_MS) return
    const sound = v.elapsed + this.companionBase - this.elapsedBase
    if (Math.abs(pictureElapsed - sound) < RESYNC_DRIFT_S) return
    this.lastResync = now
    this.send({ t: 'seek', time: sound })
  }

  /**
   * the sound voice the native output window's picture follows: the companion on a native
   * bus (picture cue seconds = its elapsed + offset)
   */
  private clockRef(): { id: number; offset: number } | undefined {
    const id = this.companion?.clockId
    if (!videoBridge().isNative(this.target) || !isTauri || id === undefined) return undefined
    return { id, offset: this.companionBase - this.elapsedBase }
  }

  /** (re)send the video at the current position */
  private sendPlay() {
    this.connected = true
    const pos = this.elapsed
    const { offset, playCount, base } = this.resumePoint(pos)
    this.elapsedBase = base
    const opts = { ...this.opts, offset, playCount, volumeDb: this.levelNow, fadeIn: pos > 0.05 ? 0 : this.opts.fadeIn }
    const clock = this.clockRef()
    this.send({ t: 'play', file: this.file, opts, fit: this.fit, holdLastFrame: this.hold, opacity: this.opacity, audio: this.audio, ...(clock ? { clock } : {}), ...(this.geometry ? { geometry: this.geometry } : {}) })
    if (this._paused) this.send({ t: 'pause' })
  }

  remoteLost() {
    if (this.finished || !this.connected) return
    this._elapsed = this.elapsed
    this.lastUpdate = performance.now()
    this.connected = false
  }

  remoteReady(playing: Set<string>) {
    if (this.finished || !this.started || playing.has(this.iid)) return
    this._elapsed = this.elapsed
    this.lastUpdate = performance.now()
    this.sendPlay()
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
    if (spec.opacity !== undefined) this.opacity = Math.max(0, Math.min(1, spec.relative ? this.opacity * spec.opacity : spec.opacity))
    if (spec.geometry) this.geometry = fadeGeometry(geometryOf(this.geometry), spec.geometry, spec.relative)
    if (spec.level !== undefined) this.levelNow = spec.relative ? this.levelNow + spec.level : spec.level
    // nobody to finish the fade on the output side: end it here
    if (spec.stopWhenDone && !this.connected) setTimeout(() => this.remoteEnded(), spec.duration * 1000)
    this.send({ t: 'fadeSpec', spec })
    // the companion follows level / pan / rate / matrix; opacity is the video's alone
    if (this.companion && (spec.level !== undefined || spec.pan !== undefined || spec.rate !== undefined || spec.matrix))
      this.companion.fade?.({ ...spec, opacity: undefined, stopWhenDone: false })
  }

  /** the cue's geometry was edited while it plays: the output follows at once */
  setGeometry(g: Geometry | undefined) {
    if (this.finished) return
    this.geometry = g ? geometryOf(g) : undefined
    this.send({ t: 'fadeSpec', spec: { duration: 0, curve: 'linear', intensity: 0.5, relative: false, geometry: setAll(g), stopWhenDone: false } })
  }

  /** the cue's range or loops were edited while it plays: sound and picture carry on under it */
  replan(spec: PlanSpec) {
    if (this.finished) return
    Object.assign(this.opts, { startAt: spec.startAt, endAt: spec.endAt, slices: spec.slices, firstSlicePlayCount: spec.firstSlicePlayCount, playCount: spec.playCount })
    this.companion?.replan?.(spec)
    this.send({ t: 'replan', spec })
  }

  devamp(mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    this.devampCb = onSliceEnd ?? null
    this.companion?.devamp?.(mode)
    this.send({ t: 'devamp', mode })
  }

  duck(gain: number, seconds: number) {
    this.companion?.duck?.(gain, seconds)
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
    this.companion?.seek?.(time)
    this.send({ t: 'seek', time })
  }

  /** while OBS is away, the end is detected here */
  tick() {
    if (this.connected || this.finished || this._paused || !this.started || this.opts.playCount === 0) return
    const total = this.remoteDuration || (this.passLen * Math.max(1, this.opts.playCount)) / this.rate
    if (total > 0 && this.elapsed >= total) this.remoteEnded()
  }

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
