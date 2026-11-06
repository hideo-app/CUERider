import type { FadeSpec } from './handle'
import { dbToGain, gainToDb } from '../utils/format'
import { gainCurve, rampParam, valueCurve } from './curves'

/**
 * Shared output chain of a voice: input → StereoPanner → level → duck → trim → destination.
 * Owns the level / pan / duck ramps and the "stop when done" timer.
 */
export class VoiceChain {
  readonly level: GainNode
  readonly duckNode: GainNode
  readonly trimNode: GainNode
  /** chain input */
  readonly panner: StereoPannerNode
  private ctx: AudioContext
  private stopTimeout: ReturnType<typeof setTimeout> | null = null

  constructor(ctx: AudioContext, destination: AudioNode, opts: { trimDb?: number; pan: number }) {
    this.ctx = ctx
    this.level = ctx.createGain()
    this.duckNode = ctx.createGain()
    this.trimNode = ctx.createGain()
    this.trimNode.gain.value = dbToGain(opts.trimDb ?? 0)
    this.panner = ctx.createStereoPanner()
    this.panner.pan.value = Math.max(-1, Math.min(1, opts.pan || 0))
    this.panner.connect(this.level).connect(this.duckNode).connect(this.trimNode).connect(destination)
  }

  get levelDb(): number {
    return gainToDb(this.level.gain.value)
  }

  rampLevel(gain: number, seconds: number, curve: FadeSpec['curve'], intensity = 0.5) {
    rampParam(this.level.gain, this.ctx, gainCurve(this.level.gain.value, gain, curve, intensity), seconds)
  }

  /** level and pan parts of a fade (relative level capped at +12 dB) */
  fadeLevelPan(spec: FadeSpec) {
    if (spec.level !== undefined) {
      const db = spec.relative ? Math.min(12, this.levelDb + spec.level) : spec.level
      this.rampLevel(dbToGain(db), spec.duration, spec.curve, spec.intensity)
    }
    if (spec.pan !== undefined) {
      const to = Math.max(-1, Math.min(1, spec.relative ? this.panner.pan.value + spec.pan : spec.pan))
      rampParam(this.panner.pan, this.ctx, valueCurve(this.panner.pan.value, to, spec.curve, spec.intensity), spec.duration)
    }
  }

  duck(gain: number, seconds: number) {
    const now = this.ctx.currentTime
    const g = this.duckNode.gain
    g.cancelScheduledValues(now)
    g.setValueAtTime(g.value, now)
    g.linearRampToValueAtTime(gain, now + Math.max(0.01, seconds))
  }

  /** run `cb` once a fade of `seconds` is over (replaces any pending one) */
  scheduleFinish(seconds: number, cb: () => void) {
    this.clearFinish()
    this.stopTimeout = setTimeout(cb, seconds * 1000 + 30)
  }

  clearFinish() {
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
  }

  /** may throw if already disconnected */
  disconnect() {
    this.level.disconnect()
    this.duckNode.disconnect()
    this.trimNode.disconnect()
    this.panner.disconnect()
  }
}
