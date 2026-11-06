import type { FadeSpec, Handle } from './handle'
import { dbToGain, gainToDb } from '../utils/format'
import { t } from '../i18n'
import { SegmentPlan, buildSegments, type Pass } from './segments'
import { gainCurve, rampParam, valueCurve } from './curves'

export interface VoiceOptions {
  url: string
  volumeDb: number
  /** post-fader trim (not affected by fades) */
  trimDb?: number
  startAt: number
  endAt: number
  fadeIn: number
  fadeOut: number
  /** legacy: infinite loop */
  loop: boolean
  /** 1 once · n times · 0 infinite (wins over `loop` when set) */
  playCount?: number
  slices?: { time: number; playCount: number }[]
  firstSlicePlayCount?: number
  rate?: number
  preservePitch?: boolean
  pan: number
  /** start this many seconds after startAt (Load to time) */
  offset?: number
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
  protected level: GainNode
  protected duckNode: GainNode
  protected trimNode: GainNode
  protected panner: StereoPannerNode
  protected opts: VoiceOptions
  protected plan: SegmentPlan
  protected finished = false
  private endFading = false
  private manualFade = false
  private stopTimeout: ReturnType<typeof setTimeout> | null = null
  private _paused = false
  private devampCb: (() => void) | null = null
  private devampIndex = -1
  private rateFade: { from: number; to: number; start: number; dur: number } | null = null
  /** opacity is handled by the video output; kept here for relative fades */
  opacity = 1
  onEnded?: () => void
  onError?: (msg: string) => void
  /** video output hook for opacity fades */
  onOpacity?: (value: number, seconds: number) => void
  /** when false the element keeps its source after ending (video "hold last frame") */
  unloadOnEnd = true

  constructor(ctx: AudioContext, destination: AudioNode, el: HTMLMediaElement, opts: VoiceOptions) {
    this.ctx = ctx
    this.el = el
    this.opts = opts
    this.level = ctx.createGain()
    this.duckNode = ctx.createGain()
    this.trimNode = ctx.createGain()
    this.trimNode.gain.value = dbToGain(opts.trimDb ?? 0)
    this.panner = ctx.createStereoPanner()
    this.panner.pan.value = Math.max(-1, Math.min(1, opts.pan || 0))
    this.panner.connect(this.level)
    this.level.connect(this.duckNode)
    this.duckNode.connect(this.trimNode)
    this.trimNode.connect(destination)
    this.plan = new SegmentPlan([], 1)
    el.crossOrigin = 'anonymous'
    el.preload = 'auto'
    el.addEventListener('ended', this.handleEnded)
    el.addEventListener('error', this.handleError)
  }

  protected get playCount(): number {
    if (this.opts.playCount !== undefined) return this.opts.playCount
    return this.opts.loop ? 0 : 1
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
    return gainToDb(this.level.gain.value)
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
    this.el.src = this.opts.url
    if (!this.source) {
      this.source = this.ctx.createMediaElementSource(this.el)
      this.source.connect(this.panner)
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
    const g = this.level.gain
    g.cancelScheduledValues(now)
    if (this.opts.fadeIn > 0) {
      g.setValueAtTime(0, now)
      g.linearRampToValueAtTime(this.targetGain, now + this.opts.fadeIn)
    } else g.setValueAtTime(this.targetGain, now)
    await this.el.play()
  }

  /** called periodically by the transport */
  tick() {
    if (this.finished || this._paused) return
    this.stepRateFade()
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
      this.rampLevel(0, remaining, 'linear')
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

  protected rampLevel(gain: number, seconds: number, curve: FadeSpec['curve'], intensity = 0.5) {
    const from = this.level.gain.value
    rampParam(this.level.gain, this.ctx, gainCurve(from, gain, curve, intensity), seconds)
  }

  /** legacy simple fade */
  fadeTo(gain: number, seconds: number, stopWhenDone: boolean) {
    this.fade({ duration: seconds, curve: 'linear', intensity: 0.5, relative: false, level: gainToDb(gain), stopWhenDone })
  }

  /** QLab fade: level / pan / rate / opacity, absolute or relative, with a curve */
  fade(spec: FadeSpec) {
    if (this.finished) return
    this.manualFade = true
    this.endFading = false
    if (spec.level !== undefined) {
      const db = spec.relative ? Math.min(12, this.levelDb + spec.level) : spec.level
      this.rampLevel(dbToGain(db), spec.duration, spec.curve, spec.intensity)
    }
    if (spec.pan !== undefined) {
      const to = Math.max(-1, Math.min(1, spec.relative ? this.panner.pan.value + spec.pan : spec.pan))
      rampParam(this.panner.pan, this.ctx, valueCurve(this.panner.pan.value, to, spec.curve, spec.intensity), spec.duration)
    }
    if (spec.rate !== undefined) {
      const to = Math.max(0.03, Math.min(33, spec.relative ? this.rate * spec.rate : spec.rate))
      this.rateFade = { from: this.rate, to, start: performance.now(), dur: Math.max(0.01, spec.duration) }
    }
    if (spec.opacity !== undefined) {
      const to = Math.max(0, Math.min(1, spec.relative ? this.opacity * spec.opacity : spec.opacity))
      this.opacity = to
      this.onOpacity?.(to, spec.duration)
    }
    if (spec.stopWhenDone) this.scheduleFinish(spec.duration)
  }

  duck(gain: number, seconds: number) {
    const now = this.ctx.currentTime
    const g = this.duckNode.gain
    g.cancelScheduledValues(now)
    g.setValueAtTime(g.value, now)
    g.linearRampToValueAtTime(gain, now + Math.max(0.01, seconds))
  }

  devamp(mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    this.plan.devamp(mode)
    this.devampIndex = this.plan.pass?.index ?? -1
    this.devampCb = onSliceEnd ?? null
  }

  /** jump to a position (seconds of play time from the trimmed start) */
  seek(time: number) {
    if (this.finished) return
    const fileTime = Math.min(this.end - 0.05, this.opts.startAt + Math.max(0, time) * this.rate)
    this.plan.restartAt(fileTime)
    this.el.currentTime = fileTime
    if (this.endFading && !this.manualFade) {
      // rewound out of the end fade: restore level and re-arm it
      this.endFading = false
      this.rampLevel(this.targetGain, 0.05, 'linear')
    }
  }

  stop(fade: number) {
    if (this.finished) return
    if (fade <= 0) return this.finish()
    this.fade({ duration: fade, curve: 'scurve', intensity: 0.5, relative: false, level: -60, stopWhenDone: true })
  }

  private scheduleFinish(seconds: number) {
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.stopTimeout = setTimeout(() => this.finish(), seconds * 1000 + 30)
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
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.el.pause()
    this.el.removeEventListener('ended', this.handleEnded)
    this.el.removeEventListener('error', this.handleError)
    try {
      this.source?.disconnect()
      this.level.disconnect()
      this.duckNode.disconnect()
      this.trimNode.disconnect()
      this.panner.disconnect()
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
