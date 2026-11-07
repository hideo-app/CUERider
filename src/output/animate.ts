// Picture fades on the web outputs (opacity, geometry) with the Fade cue's exact curve:
// Web Animations with keyframes sampled from the curve, so they look the same in any
// browser (no CSS `linear()` needed, e.g. OBS's) and as on the native outputs.

import { shape } from '../engine/curves'
import type { FadeCurveKind } from '../engine/handle'
import { geometryOf, type Geometry } from '../model/geometry'

export interface Curve {
  kind: FadeCurveKind
  intensity: number
}

export const LINEAR: Curve = { kind: 'linear', intensity: 0.5 }
/** text fades in and out (CSS "ease" before) */
export const SMOOTH: Curve = { kind: 'scurve', intensity: 0.5 }

const STEPS = 24

/** a ramp of numbers in flight, to know where it is when a new one starts */
interface Run {
  from: number[]
  to: number[]
  t0: number
  ms: number
  curve: Curve
  anim: Animation | null
}

const runs = new WeakMap<Element, Map<string, Run>>()

function valueAt(r: Run, now: number): number[] {
  if (r.ms <= 0) return r.to
  const t = Math.min(1, Math.max(0, (now - r.t0) / r.ms))
  return r.from.map((f, i) => f + (r.to[i] - f) * shape(r.curve.kind, t, r.to[i] > f, r.curve.intensity))
}

/**
 * moves `el`'s numbers `key` to `to` in `seconds` along `curve`; `render` turns numbers into
 * CSS properties. Where it is now: `start` the first time, else wherever the last ramp is
 */
function ramp(el: HTMLElement, key: string, start: number[], to: number[], seconds: number, curve: Curve, render: (v: number[]) => Keyframe) {
  let m = runs.get(el)
  if (!m) runs.set(el, (m = new Map()))
  const now = performance.now()
  const prev = m.get(key)
  const from = prev ? valueAt(prev, now) : start
  prev?.anim?.cancel()
  const end = render(to)
  // the end values stay on the element (after the animation, and for the next one)
  Object.assign(el.style, end)
  const ms = Math.max(0, seconds * 1000)
  if (ms < 1) {
    m.set(key, { from: to, to, t0: now, ms: 0, curve, anim: null })
    return
  }
  const frames: Keyframe[] = []
  for (let i = 0; i <= STEPS; i++) {
    const t = i / STEPS
    const v = from.map((f, k) => f + (to[k] - f) * shape(curve.kind, t, to[k] > f, curve.intensity))
    frames.push({ ...render(v), offset: t })
  }
  let anim: Animation | null = null
  try {
    anim = el.animate(frames, { duration: ms, easing: 'linear', fill: 'none' })
  } catch {
    /* no Web Animations: the end values are already there */
  }
  m.set(key, { from, to, t0: now, ms, curve, anim })
}

export function animateOpacity(el: HTMLElement, from: number, to: number, seconds: number, curve: Curve) {
  ramp(el, 'opacity', [from], [to], seconds, curve, ([o]) => ({ opacity: String(o) }))
}

/** where the picture is inside its element (a contained video is letterboxed) */
export type BoxOf = (el: HTMLElement) => { x: number; y: number; w: number; h: number }

export function animateGeometry(el: HTMLElement, from: Geometry, to: Geometry, seconds: number, curve: Curve, box: BoxOf) {
  const nums = (g: Geometry) => {
    const v = geometryOf(g)
    return [v.x, v.y, v.scale, v.scaleY ?? v.scale, v.rotation, v.crop.l, v.crop.r, v.crop.t, v.crop.b]
  }
  const b = box(el)
  const W = el.clientWidth || innerWidth
  const H = el.clientHeight || innerHeight
  ramp(el, 'geometry', nums(from), nums(to), seconds, curve, ([x, y, sx, sy, rot, l, r, t, bt]) => ({
    translate: `${x}vw ${y}vh`,
    rotate: `${rot}deg`,
    scale: `${sx} ${sy}`,
    clipPath: `inset(${b.y + (b.h * t) / 100}px ${W - b.x - b.w + (b.w * r) / 100}px ${H - b.y - b.h + (b.h * bt) / 100}px ${b.x + (b.w * l) / 100}px)`,
  }))
}
