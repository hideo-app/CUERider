import type { GeoFade } from '../model/geometry'
import type { FadeCurve, FxSlot } from '../types'
import type { PlanSpec } from './nativeAudio'
/** Common interface for anything that "runs" after a cue is fired */
export interface Handle {
  readonly elapsed: number
  /** total length in seconds, 0 = unknown / infinite (loop) */
  readonly duration: number
  readonly paused: boolean
  start(): Promise<void>
  stop(fade: number): void
  pause(): void
  resume(): void
  /** optional: jump to a position in seconds (media only) */
  seek?(t: number): void
  /** optional: QLab-style fade of several parameters (media / visual cues) */
  fade?(spec: FadeSpec): void
  /** optional: leave the current loop (slice or whole cue); `onSliceEnd` fires when it is left */
  devamp?(mode: 'slice' | 'cue', onSliceEnd?: () => void): void
  /** the cue's range or loops were edited while it plays: it carries on under the new plan */
  replan?(plan: PlanSpec): void
  /** optional: extra gain for ducking (1 = none), applied with its own ramp */
  duck?(gain: number, seconds: number): void
  /** optional: the cue's effects changed while it plays (Web Audio voices) */
  setEffects?(list: FxSlot[] | undefined): void
  /** optional: gain reduction per effect since the last read (Web Audio voices) */
  fxGr?(): number[]
  /** native engine voice id: a video picture on the output window follows its clock */
  readonly clockId?: number
  /** current values, for "relative" fades and "set from target" */
  readonly levelDb?: number
  tick(): void
  onEnded?: () => void
}

/** the fade curves of a cue (types.ts) */
export type FadeCurveKind = FadeCurve

export interface FadeSpec {
  duration: number
  curve: FadeCurveKind
  intensity: number
  relative: boolean
  /** dB */
  level?: number
  pan?: number
  rate?: number
  /** 0…1 */
  opacity?: number
  /** crosspoints and output levels to fade to (dB) */
  matrix?: { matrix: (number | null)[][]; outLevels: number[] }
  /** effect parameters to fade (the target's slots by id) */
  fx?: { slot: string; param: string; value: number; owner?: string }[]
  /** picture position, scale, rotation, crop (relative: added, scale multiplied) */
  geometry?: GeoFade
  stopWhenDone: boolean
  /** a value ridden from outside (OSC), not a Fade cue: the cue's own fade-out at the end
   * still happens (a level that comes during it is left out) */
  ride?: boolean
}


/** Pausable countdown timer based on performance.now() */
export class Timer {
  private startedAt = 0
  private accumulated = 0
  private timeout: ReturnType<typeof setTimeout> | null = null
  private _paused = false
  private done = false
  readonly duration: number
  private readonly cb: () => void

  /** `already`: seconds counted before start (a timer taken over after a page reload) */
  constructor(duration: number, cb: () => void, already = 0) {
    this.duration = duration
    this.cb = cb
    this.accumulated = Math.max(0, already)
  }

  get elapsed(): number {
    if (this.done) return this.duration
    if (this._paused) return this.accumulated
    return this.accumulated + (performance.now() - this.startedAt) / 1000
  }

  get paused() {
    return this._paused
  }

  start() {
    this.startedAt = performance.now()
    this.schedule()
  }

  private schedule() {
    const remaining = Math.max(0, this.duration - this.accumulated)
    // setTimeout overflows above ~24.8 days: treat as "runs until stopped"
    if (!isFinite(remaining) || remaining > 2_000_000) return
    this.timeout = setTimeout(() => {
      this.done = true
      this.cb()
    }, remaining * 1000)
  }

  pause() {
    if (this._paused || this.done) return
    this.accumulated += (performance.now() - this.startedAt) / 1000
    this._paused = true
    if (this.timeout) clearTimeout(this.timeout)
  }

  resume() {
    if (!this._paused || this.done) return
    this._paused = false
    this.startedAt = performance.now()
    this.schedule()
  }

  cancel() {
    this.done = true
    if (this.timeout) clearTimeout(this.timeout)
  }
}

/** Handle for Wait and Fade cues: just a timer with an optional side effect */
export class TimerHandle implements Handle {
  private timer: Timer
  onEnded?: () => void
  private ended = false
  /** runs once when the timer ends or is stopped (e.g. a held MIDI cue sends its "off") */
  private onFinish?: () => void

  /** `duration`: seconds; Infinity = runs until stopped; `already`: seconds gone by (taken over) */
  constructor(duration: number, onFinish?: () => void, already = 0) {
    this.timer = new Timer(duration, () => this.finish(), already)
    this.onFinish = onFinish
  }

  get elapsed() {
    return this.timer.elapsed
  }
  /** 0 = runs until stopped */
  get duration() {
    return isFinite(this.timer.duration) ? this.timer.duration : 0
  }
  get paused() {
    return this.timer.paused
  }

  async start() {
    if (this.timer.duration <= 0) {
      queueMicrotask(() => this.finish())
      return
    }
    this.timer.start()
  }

  private finish() {
    if (this.ended) return
    this.ended = true
    this.timer.cancel()
    this.onFinish?.()
    this.onEnded?.()
  }

  stop() {
    this.finish()
  }
  pause() {
    this.timer.pause()
  }
  resume() {
    this.timer.resume()
  }
  tick() {}
}

/**
 * the level (dB) a voice keeps as its own after a ridden level (`ride`), undefined when the
 * fade is not a ride or has no level: a seek out of the end fade or an edit of the plan ramps
 * back to it, not to the level the cue started with (relative: added, capped at +12 dB)
 */
export function riddenLevel(stored: number, spec: FadeSpec): number | undefined {
  if (!spec.ride || spec.level === undefined) return undefined
  return spec.relative ? Math.min(12, stored + spec.level) : spec.level
}
