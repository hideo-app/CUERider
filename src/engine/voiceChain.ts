import type { FadeSpec } from './handle'
import { dbToGain, gainToDb } from '../utils/format'
import { gainCurve, rampParam, valueCurve } from './curves'
import { fadeGains, matrixGains, cueMatrix, type CueRouting, type MatrixGains } from '../model/matrix'
import type { FxSlot } from '../types'
import { WebFxChain } from './fxWorklet'

/**
 * a matrix as the Web Audio engine plays it (two channels in, two out):
 * [L→L, L→R, R→L, R→R]; a single cue output goes to both sides
 */
export function webGains(m: MatrixGains): [number, number, number, number] {
  const g = (r: number, c: number) => (r < m.rows && c < m.cols ? m.gains[r * m.cols + c] : 0)
  const row = (r: number): [number, number] => (m.cols === 1 ? [g(r, 0), g(r, 0)] : [g(r, 0), g(r, 1)])
  return m.rows === 1 ? [...row(0), 0, 0] : [...row(0), ...row(1)]
}

function routingGains(r: CueRouting | undefined): [number, number, number, number] {
  return r ? webGains(matrixGains(cueMatrix(r, r.outputs), r.outLevels, r.outputs)) : [1, 0, 0, 1]
}

/**
 * Shared output chain of a voice: input → built-in effects (pre-fader) → crosspoint matrix
 * (2×2) → StereoPanner → level → duck → trim → destination. Owns the level / pan / matrix / duck ramps and the "stop
 * when done" timer.
 */
export class VoiceChain {
  readonly level: GainNode
  readonly duckNode: GainNode
  readonly trimNode: GainNode
  /** the cue's trim (the envelope multiplies it) */
  private trimGain = 1
  /** chain input (a mono source is heard on both sides before the matrix) */
  readonly input: GainNode
  readonly panner: StereoPannerNode
  /** L→L, L→R, R→L, R→R */
  private cross: GainNode[]
  private splitter: ChannelSplitterNode
  private merger: ChannelMergerNode
  private routing: CueRouting | undefined
  private ctx: AudioContext
  private stopTimeout: ReturnType<typeof setTimeout> | null = null
  /** the cue's built-in effects (CLAP plugins only play in the desktop engine) */
  private fx: WebFxChain

  constructor(ctx: AudioContext, destination: AudioNode, opts: { trimDb?: number; pan: number; routing?: CueRouting; effects?: FxSlot[] }) {
    this.ctx = ctx
    this.routing = opts.routing
    this.input = ctx.createGain()
    this.input.channelCount = 2
    this.input.channelCountMode = 'explicit'
    this.input.channelInterpretation = 'speakers'
    this.splitter = ctx.createChannelSplitter(2)
    this.merger = ctx.createChannelMerger(2)
    this.fx = new WebFxChain(ctx, this.input, this.splitter, opts.effects)
    const g = routingGains(opts.routing)
    this.cross = [0, 1, 2, 3].map((i) => {
      const n = ctx.createGain()
      n.gain.value = g[i]
      // input channel i >> 1 → output channel i & 1
      this.splitter.connect(n, i >> 1)
      n.connect(this.merger, 0, i & 1)
      return n
    })
    this.level = ctx.createGain()
    this.duckNode = ctx.createGain()
    this.trimNode = ctx.createGain()
    this.trimGain = dbToGain(opts.trimDb ?? 0)
    this.trimNode.gain.value = this.trimGain
    this.panner = ctx.createStereoPanner()
    this.panner.pan.value = Math.max(-1, Math.min(1, opts.pan || 0))
    this.merger.connect(this.panner)
    this.panner.connect(this.level).connect(this.duckNode).connect(this.trimNode).connect(destination)
  }

  /** the level envelope's dB now (on the trim stage: fades and ducking are not touched) */
  setEnvelope(db: number) {
    const g = this.trimGain * dbToGain(db)
    if (Math.abs(this.trimNode.gain.value - g) < 1e-4) return
    this.trimNode.gain.setTargetAtTime(g, this.ctx.currentTime, 0.02)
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
    if (spec.matrix && this.routing) {
      const to = webGains(fadeGains(this.routing, spec.matrix))
      this.cross.forEach((n, i) => rampParam(n.gain, this.ctx, valueCurve(n.gain.value, to[i], spec.curve, spec.intensity), spec.duration))
    }
    if (spec.fx?.length) this.fx.fade(spec.fx, spec.duration, spec.curve, spec.intensity)
  }

  /** the cue's effects changed while it plays */
  setEffects(list: FxSlot[] | undefined) {
    this.fx.set(list)
  }

  /** gain reduction per effect since the last read */
  fxGr(): number[] {
    return this.fx.takeGr()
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
    this.fx.disconnect()
    this.level.disconnect()
    this.duckNode.disconnect()
    this.trimNode.disconnect()
    this.panner.disconnect()
    this.input.disconnect()
    this.splitter.disconnect()
    this.merger.disconnect()
    for (const n of this.cross) n.disconnect()
  }
}
