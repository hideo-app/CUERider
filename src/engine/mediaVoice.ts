import { riddenLevel, type FadeSpec, type Handle } from './handle'
import { dbToGain } from '../utils/format'
import { t } from '../i18n'
import { SegmentPlan, buildSegments, planOf, type Pass, type PlanSpec } from './segments'
import { VoiceChain } from './voiceChain'
import type { CueRouting } from '../model/matrix'
import type { EnvelopePoint, FxSlot } from '../types'
import { envelopeDb } from '../model/envelope'

export interface VoiceOptions {
  url: string
  volumeDb: number
  /** post-fader trim (not affected by fades) */
  trimDb?: number
  startAt: number
  endAt: number
  fadeIn: number
  fadeOut: number
  /** 1 once · n times · 0 infinite */
  playCount: number
  slices?: { time: number; playCount: number }[]
  firstSlicePlayCount?: number
  rate?: number
  preservePitch?: boolean
  pan: number
  /** start this many seconds after startAt (Load to time) */
  offset?: number
  /** video: fade in / end fade / stop fade also dissolve the picture (via onOpacity) */
  fadePicture?: boolean
  /** crosspoint matrix and outputs of its bus (none = default routing) */
  routing?: CueRouting
  /** effects (desktop audio engine) and whose they are ("cue:<id>") */
  effects?: FxSlot[]
  fxOwner?: string
  /** level envelope (cue seconds, dB), in time order */
  envelope?: EnvelopePoint[]
}

/**
 * One playing media element routed through Web Audio:
 * element → MediaElementSource → StereoPanner → level → duck → trim → destination
 * Fades use AudioParam curves, so they stay smooth even if the UI is busy.
 * Slices/loops are followed by seeking the element (see BufferVoice for sample-accurate loops).
 */
export class MediaVoice implements Handle {
  readonly el: HTMLMediaElement
  protected ctx: AudioContext
  private source: MediaElementAudioSourceNode | null = null
  protected chain: VoiceChain
  protected opts: VoiceOptions
  protected plan: SegmentPlan
  protected finished = false
  private endFading = false
  private manualFade = false
  private _paused = false
  private devampCb: (() => void) | null = null
  private devampIndex = -1
  private rateFade: { from: number; to: number; start: number; dur: number } | null = null
  /** opacity is handled by the video output; kept here for relative fades */
  opacity = 1
  onEnded?: () => void
  onError?: (msg: string) => void
  /** video output hook for opacity fades */
  onOpacity?: (value: number, seconds: number, curve?: { kind: FadeSpec['curve']; intensity: number }) => void
  /** when false the element keeps its source after ending (video "hold last frame") */
  unloadOnEnd = true

  constructor(ctx: AudioContext, destination: AudioNode, el: HTMLMediaElement, opts: VoiceOptions) {
    this.ctx = ctx
    this.el = el
    this.opts = opts
    this.chain = new VoiceChain(ctx, destination, opts)
    this.plan = new SegmentPlan([], 1)
    el.crossOrigin = 'anonymous'
    el.preload = 'auto'
    el.addEventListener('ended', this.handleEnded)
    el.addEventListener('error', this.handleError)
  }

  protected get playCount(): number {
    return this.opts.playCount
  }

  protected get rate(): number {
    return this.opts.rate && this.opts.rate > 0 ? this.opts.rate : 1
  }

  get elapsed(): number {
    return this.plan.elapsed(this.el.currentTime) / this.rate
  }

  /** file end (seconds) */
  get end(): number {
    const d = isFinite(this.el.duration) ? this.el.duration : 0
    return this.opts.endAt > 0 ? (d ? Math.min(this.opts.endAt, d) : this.opts.endAt) : d
  }

  get duration(): number {
    return this.plan.totalTime() / this.rate
  }

  get paused() {
    return this._paused
  }

  get levelDb(): number {
    return this.chain.levelDb
  }

  private get targetGain() {
    return dbToGain(this.opts.volumeDb)
  }

  protected buildPlan() {
    const segs = buildSegments(this.opts.startAt, this.end, this.opts.slices ?? [], this.opts.firstSlicePlayCount ?? 1)
    this.plan = new SegmentPlan(segs, this.playCount)
  }

  async start(): Promise<void> {
    if (this.ctx.state === 'suspended') await this.ctx.resume()
    // a preloaded element already holds this file (and its metadata): keep it
    if (!this.el.src || this.el.src !== new URL(this.opts.url, location.href).href) this.el.src = this.opts.url
    if (!this.source) {
      this.source = this.ctx.createMediaElementSource(this.el)
      this.source.connect(this.chain.input)
    }
    await new Promise<void>((resolve, reject) => {
      if (this.el.readyState >= 1) return resolve()
      const ok = () => {
        cleanup()
        resolve()
      }
      const ko = () => {
        cleanup()
        reject(new Error(t('err.mediaLoad')))
      }
      const cleanup = () => {
        this.el.removeEventListener('loadedmetadata', ok)
        this.el.removeEventListener('error', ko)
      }
      this.el.addEventListener('loadedmetadata', ok)
      this.el.addEventListener('error', ko)
    })
    this.buildPlan()
    const first = this.plan.next()
    if (!first) throw new Error(t('err.playback'))
    const offset = this.opts.offset ?? 0
    if (offset > 0) {
      this.plan.restartAt(this.opts.startAt + offset)
      this.el.currentTime = this.opts.startAt + offset
    } else if (first.start > 0) this.el.currentTime = first.start
    this.el.playbackRate = this.rate
    ;(this.el as HTMLMediaElement & { preservesPitch?: boolean }).preservesPitch = this.opts.preservePitch ?? true
    const now = this.ctx.currentTime
    const g = this.chain.level.gain
    g.cancelScheduledValues(now)
    if (this.opts.fadeIn > 0) {
      g.setValueAtTime(0, now)
      g.linearRampToValueAtTime(this.targetGain, now + this.opts.fadeIn)
    } else g.setValueAtTime(this.targetGain, now)
    await this.el.play()
    // the output starts the element transparent when it fades in
    if (this.opts.fadePicture && this.opts.fadeIn > 0) this.onOpacity?.(this.opacity, this.opts.fadeIn)
  }

  /** called periodically by the transport */
  tick() {
    if (this.finished || this._paused) return
    this.stepRateFade()
    if (this.opts.envelope?.length) this.chain.setEnvelope(envelopeDb(this.opts.envelope, this.elapsed))
    const pass = this.plan.pass
    if (!pass) return
    const pos = this.el.currentTime
    if (pos >= pass.end - 0.02) this.advance(pass)
    else this.maybeEndFade(pass, pos)
  }

  private advance(prev: Pass) {
    const next = this.plan.next()
    if (this.devampCb && (prev.index === this.devampIndex || !next || next.index !== prev.index)) {
      const cb = this.devampCb
      this.devampCb = null
      cb()
      if (this.finished) return
    }
    if (!next) return this.finish()
    // contiguous slice: keep playing; loop / skip: seek
    if (Math.abs(next.start - prev.end) > 0.03 || next.index === prev.index) this.el.currentTime = next.start
  }

  private maybeEndFade(pass: Pass, pos: number) {
    if (this.opts.fadeOut <= 0 || this.endFading || this.manualFade || !this.plan.lastPass) return
    const remaining = (pass.end - pos) / this.rate
    if (remaining <= this.opts.fadeOut) {
      this.endFading = true
      this.chain.rampLevel(0, remaining, 'linear')
      if (this.opts.fadePicture) this.onOpacity?.(0, remaining)
    }
  }

  private stepRateFade() {
    const f = this.rateFade
    if (!f) return
    const k = Math.min(1, (performance.now() - f.start) / 1000 / f.dur)
    const r = f.from + (f.to - f.from) * k
    this.el.playbackRate = r
    this.opts.rate = r
    if (k >= 1) this.rateFade = null
  }

  /** QLab fade: level / pan / rate / opacity, absolute or relative, with a curve */
  setEffects(list: FxSlot[] | undefined) {
    this.chain.setEffects(list)
  }

  fxGr(): number[] {
    return this.chain.fxGr()
  }

  fade(spec: FadeSpec) {
    if (this.finished) return
    if (spec.ride) {
      // the voice's own level from now on (a seek or an edit goes back to it, as BufferVoice)
      const ridden = riddenLevel(this.opts.volumeDb, spec)
      if (ridden !== undefined) this.opts.volumeDb = ridden
      // the end fade stays: during it a ridden level is left out (it starts from the level
      // there is when it comes, so a level ridden before it needs nothing more)
      this.chain.fadeLevelPan(this.endFading ? { ...spec, level: undefined } : spec)
    } else {
      this.manualFade = true
      this.endFading = false
      this.chain.fadeLevelPan(spec)
    }
    if (spec.rate !== undefined) {
      const to = Math.max(0.03, Math.min(33, spec.relative ? this.rate * spec.rate : spec.rate))
      this.rateFade = { from: this.rate, to, start: performance.now(), dur: Math.max(0.01, spec.duration) }
    }
    if (spec.opacity !== undefined) {
      const to = Math.max(0, Math.min(1, spec.relative ? this.opacity * spec.opacity : spec.opacity))
      this.opacity = to
      this.onOpacity?.(to, spec.duration, { kind: spec.curve, intensity: spec.intensity })
    }
    if (spec.stopWhenDone) this.chain.scheduleFinish(spec.duration, () => this.finish())
  }

  duck(gain: number, seconds: number) {
    this.chain.duck(gain, seconds)
  }

  devamp(mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    this.plan.devamp(mode)
    this.devampIndex = this.plan.pass?.index ?? -1
    this.devampCb = onSliceEnd ?? null
  }

  /** the cue's range or loops were edited while it plays: from where it is, under the new plan */
  replan(p: PlanSpec) {
    if (this.finished) return
    const index = this.plan.pass?.index ?? 0
    const old = this.plan
    Object.assign(this.opts, planOf(p))
    this.buildPlan()
    const time = this.plan.resumePoint(old, index, this.el.currentTime)
    this.plan.restartAt(time)
    // a devamp taken holds under the new plan; one waiting for its slice end waits for this pass's
    this.plan.carryDevamp(old)
    if (this.devampCb) this.devampIndex = this.plan.pass?.index ?? -1
    if (Math.abs(time - this.el.currentTime) > 0.01) this.el.currentTime = time
    // as the native engine: the end may have moved, the end fade is armed again from the new one
    this.leaveEndFade()
  }

  /** out of the end fade (a seek back, a new end): its level back, the fade armed again */
  private leaveEndFade() {
    if (this.endFading && !this.manualFade) {
      this.endFading = false
      this.chain.rampLevel(this.targetGain, 0.05, 'linear')
    }
  }

  /** jump to a position (seconds of play time from the trimmed start) */
  seek(time: number) {
    if (this.finished) return
    const fileTime = Math.min(this.end - 0.05, this.opts.startAt + Math.max(0, time) * this.rate)
    this.plan.restartAt(fileTime)
    this.el.currentTime = fileTime
    this.leaveEndFade()
  }

  stop(fade: number) {
    if (this.finished) return
    if (fade <= 0) return this.finish()
    if (this.opts.fadePicture) this.onOpacity?.(0, fade)
    this.fade({ duration: fade, curve: 'scurve', intensity: 0.5, relative: false, level: -60, stopWhenDone: true })
  }

  pause() {
    if (this.finished || this._paused) return
    this._paused = true
    this.el.pause()
  }

  resume() {
    if (this.finished || !this._paused) return
    this._paused = false
    this.el.play().catch(() => {})
  }

  private handleEnded = () => {
    const pass = this.plan.pass
    if (pass && !this.finished) {
      this.advance(pass)
      if (!this.finished) this.el.play().catch(() => {})
    } else this.finish()
  }

  private handleError = () => {
    if (this.finished) return
    this.onError?.(this.el.error?.message || t('err.playback'))
    this.finish()
  }

  protected finish() {
    if (this.finished) return
    this.finished = true
    this.chain.clearFinish()
    this.el.pause()
    this.el.removeEventListener('ended', this.handleEnded)
    this.el.removeEventListener('error', this.handleError)
    try {
      this.source?.disconnect()
      this.chain.disconnect()
    } catch {
      /* already disconnected */
    }
    if (this.unloadOnEnd) {
      this.el.removeAttribute('src')
      this.el.load()
    }
    this.onEnded?.()
  }
}
