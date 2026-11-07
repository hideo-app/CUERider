/**
 * Fade curves (QLab: S-curve default, linear, parametric/equal-power).
 * Values are linear gains; the curve goes from `from` to `to` in `points` steps.
 */
import type { FadeCurveKind } from './handle'

const SILENCE = 0.001 // -60 dB

function smoothstep(t: number) {
  return t * t * (3 - 2 * t)
}

/** shape 0…1 → 0…1 for the given curve */
export function shape(kind: FadeCurveKind, t: number, rising: boolean, intensity = 0.5): number {
  switch (kind) {
    case 'linear':
      return t
    case 'parametric': {
      // equal power at intensity 0.5; lower = gentler start, higher = steeper start
      const k = Math.pow(2, (0.5 - intensity) * 4)
      const base = rising ? Math.sin((t * Math.PI) / 2) : 1 - Math.cos((t * Math.PI) / 2)
      return Math.pow(base, k)
    }
    case 'scurve':
    default:
      return smoothstep(t)
  }
}

let linearOk: boolean | null = null

/**
 * a Fade cue's curve as a CSS easing (picture fades on the web outputs): sampled with
 * `linear()` where the browser has it, else the closest built-in one
 */
export function cssEasing(kind: FadeCurveKind | undefined, intensity = 0.5, rising = true): string {
  if (!kind || kind === 'linear') return 'linear'
  if (linearOk === null) linearOk = typeof CSS !== 'undefined' && !!CSS.supports?.('transition-timing-function', 'linear(0, 1)')
  if (!linearOk) return kind === 'scurve' ? 'ease-in-out' : rising ? 'ease-out' : 'ease-in'
  const pts = Array.from({ length: 21 }, (_, i) => shape(kind, i / 20, rising, intensity).toFixed(4))
  return `linear(${pts.join(', ')})`
}

/**
 * Gain curve. S-curves interpolate in dB (natural to the ear), linear and parametric
 * work on linear gain (equal-gain / equal-power).
 */
export function gainCurve(from: number, to: number, kind: FadeCurveKind, intensity = 0.5, points = 64): Float32Array<ArrayBuffer> {
  const out = new Float32Array(points)
  const rising = to > from
  if (kind === 'scurve') {
    const a = 20 * Math.log10(Math.max(from, SILENCE))
    const b = 20 * Math.log10(Math.max(to, SILENCE))
    for (let i = 0; i < points; i++) {
      const s = smoothstep(i / (points - 1))
      const g = Math.pow(10, (a + (b - a) * s) / 20)
      out[i] = g <= SILENCE * 1.01 ? 0 : g
    }
  } else {
    for (let i = 0; i < points; i++) out[i] = from + (to - from) * shape(kind, i / (points - 1), rising, intensity)
  }
  out[0] = from
  out[points - 1] = to
  return out
}

/** value curve for non-gain params (pan, opacity): same shape, linear values */
export function valueCurve(from: number, to: number, kind: FadeCurveKind, intensity = 0.5, points = 64): Float32Array<ArrayBuffer> {
  const out = new Float32Array(points)
  const rising = to > from
  for (let i = 0; i < points; i++) out[i] = from + (to - from) * shape(kind, i / (points - 1), rising, intensity)
  return out
}

/** apply a curve to an AudioParam starting now */
export function rampParam(param: AudioParam, ctx: BaseAudioContext, curve: Float32Array<ArrayBuffer>, seconds: number) {
  const now = ctx.currentTime
  param.cancelScheduledValues(now)
  if (seconds <= 0.01) {
    param.setValueAtTime(curve[curve.length - 1], now)
    return
  }
  param.setValueAtTime(curve[0], now)
  param.setValueCurveAtTime(curve, now + 0.005, seconds)
}
