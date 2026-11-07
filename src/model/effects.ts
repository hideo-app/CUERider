// Effect chains: the built-in effects' parameters (same keys and defaults as
// src-tauri/src/audio/fx/builtin.rs), new slots, and the EQ's response for drawing it.

import type { ClapRef, FxKind, FxSlot } from '../types'
import { uid } from '../utils/format'

export type FxUnit = 'db' | 'hz' | 'ms' | 'ratio' | 'pct' | 'q' | 'on'

export interface FxParamDef {
  key: string
  def: number
  min: number
  max: number
  step: number
  unit: FxUnit
  /** log scale on the slider (frequencies, times) */
  log?: boolean
}

const p = (key: string, def: number, min: number, max: number, step: number, unit: FxUnit, log = false): FxParamDef => ({ key, def, min, max, step, unit, log })

export const EQ_BANDS = ['hp', 'ls', 'p1', 'p2', 'p3', 'p4', 'hs', 'lp'] as const
export type EqBand = (typeof EQ_BANDS)[number]
const EQ_DEFAULTS: Record<EqBand, [number, number]> = {
  hp: [80, 0.707],
  ls: [120, 0.707],
  p1: [250, 1],
  p2: [1000, 1],
  p3: [3000, 1],
  p4: [8000, 1],
  hs: [8000, 0.707],
  lp: [16000, 0.707],
}

const EQ_PARAMS: FxParamDef[] = [
  ...EQ_BANDS.flatMap((b) => [
    p(`${b}On`, 0, 0, 1, 1, 'on'),
    p(`${b}Freq`, EQ_DEFAULTS[b][0], 20, 20000, 1, 'hz', true),
    p(`${b}Gain`, 0, -24, 24, 0.1, 'db'),
    p(`${b}Q`, EQ_DEFAULTS[b][1], 0.1, 18, 0.01, 'q', true),
  ]),
  p('gain', 0, -24, 24, 0.1, 'db'),
]

export const FX_PARAMS: Record<Exclude<FxKind, 'clap'>, FxParamDef[]> = {
  eq: EQ_PARAMS,
  comp: [
    p('threshold', -20, -60, 0, 0.5, 'db'),
    p('ratio', 4, 1, 20, 0.1, 'ratio', true),
    p('knee', 6, 0, 24, 0.5, 'db'),
    p('attack', 10, 0.1, 200, 0.1, 'ms', true),
    p('release', 150, 5, 3000, 1, 'ms', true),
    p('makeup', 0, -12, 36, 0.5, 'db'),
    p('rms', 0, 0, 1, 1, 'on'),
  ],
  limiter: [p('ceiling', -1, -30, 0, 0.1, 'db'), p('release', 50, 1, 1000, 1, 'ms', true), p('gain', 0, -12, 24, 0.1, 'db')],
  gate: [
    p('threshold', -50, -90, 0, 0.5, 'db'),
    p('range', -80, -80, 0, 0.5, 'db'),
    p('attack', 1, 0.05, 100, 0.05, 'ms', true),
    p('hold', 50, 0, 2000, 1, 'ms'),
    p('release', 150, 5, 3000, 1, 'ms', true),
  ],
  delay: [p('time', 250, 1, 2000, 1, 'ms', true), p('feedback', 30, 0, 95, 1, 'pct'), p('mix', 30, 0, 100, 1, 'pct')],
}

/** effects in a chain at most (as the engine) */
export const MAX_FX = 16

export function paramDef(kind: FxKind, key: string): FxParamDef | undefined {
  return kind === 'clap' ? undefined : FX_PARAMS[kind].find((d) => d.key === key)
}

/** a built-in parameter's value (its default when not set) */
export function fxValue(slot: FxSlot, key: string): number {
  const v = slot.params[key]
  if (typeof v === 'number' && Number.isFinite(v)) return v
  return paramDef(slot.kind, key)?.def ?? 0
}

export function newFxSlot(kind: FxKind, clap?: ClapRef): FxSlot {
  const s: FxSlot = { id: uid(), kind, bypass: false, params: {} }
  if (kind === 'clap' && clap) s.clap = { ...clap }
  return s
}

/** a copy with new ids (pasting effects) */
export function cloneEffects(list: FxSlot[] | undefined): FxSlot[] {
  return (list ?? []).map((s) => ({ ...JSON.parse(JSON.stringify(s)), id: uid() }))
}

/** a chain as stored in a show, cleaned (unknown kinds, bad values out) */
export function fixEffects(raw: unknown): FxSlot[] | undefined {
  if (!Array.isArray(raw)) return undefined
  const kinds: FxKind[] = ['eq', 'comp', 'limiter', 'gate', 'delay', 'clap']
  const out: FxSlot[] = []
  for (const r of raw.slice(0, MAX_FX)) {
    if (!r || typeof r !== 'object') continue
    const o = r as Record<string, unknown>
    const kind = o.kind as FxKind
    if (!kinds.includes(kind)) continue
    const params: Record<string, number> = {}
    if (o.params && typeof o.params === 'object') {
      for (const [k, v] of Object.entries(o.params as Record<string, unknown>)) if (typeof v === 'number' && Number.isFinite(v)) params[k] = v
    }
    const slot: FxSlot = { id: typeof o.id === 'string' && o.id ? o.id : uid(), kind, bypass: o.bypass === true, params }
    if (kind === 'clap') {
      const c = o.clap as Record<string, unknown> | undefined
      if (!c || typeof c.path !== 'string' || typeof c.pluginId !== 'string') continue
      slot.clap = { path: c.path, pluginId: c.pluginId, name: typeof c.name === 'string' ? c.name : c.pluginId }
      if (typeof c.vendor === 'string') slot.clap.vendor = c.vendor
      if (typeof c.state === 'string') slot.clap.state = c.state
    }
    out.push(slot)
  }
  return out
}

// ---------------------------------------------------------------- EQ response

/** RBJ biquad of band `i` (same as the engine), normalised */
function coefs(i: number, freq: number, gainDb: number, q: number, rate: number) {
  const f = Math.min(Math.max(freq, 10), rate * 0.475)
  const w0 = (2 * Math.PI * f) / rate
  const sn = Math.sin(w0)
  const cs = Math.cos(w0)
  const qq = Math.min(Math.max(q, 0.1), 18)
  const alpha = sn / (2 * qq)
  const a = Math.pow(10, gainDb / 40)
  let b0: number, b1: number, b2: number, a0: number, a1: number, a2: number
  if (i === 0) [b0, b1, b2, a0, a1, a2] = [(1 + cs) / 2, -(1 + cs), (1 + cs) / 2, 1 + alpha, -2 * cs, 1 - alpha]
  else if (i === 7) [b0, b1, b2, a0, a1, a2] = [(1 - cs) / 2, 1 - cs, (1 - cs) / 2, 1 + alpha, -2 * cs, 1 - alpha]
  else if (i === 1 || i === 6) {
    const s = 2 * Math.sqrt(a) * alpha
    const sg = i === 1 ? 1 : -1
    b0 = a * (a + 1 - sg * (a - 1) * cs + s)
    b1 = sg * 2 * a * (a - 1 - sg * (a + 1) * cs)
    b2 = a * (a + 1 - sg * (a - 1) * cs - s)
    a0 = a + 1 + sg * (a - 1) * cs + s
    a1 = -sg * 2 * (a - 1 + sg * (a + 1) * cs)
    a2 = a + 1 + sg * (a - 1) * cs - s
  } else [b0, b1, b2, a0, a1, a2] = [1 + alpha * a, -2 * cs, 1 - alpha * a, 1 + alpha / a, -2 * cs, 1 - alpha / a]
  return { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: a1 / a0, a2: a2 / a0 }
}

function magDb(c: ReturnType<typeof coefs>, freq: number, rate: number): number {
  const w = (2 * Math.PI * freq) / rate
  const [cw, sw, c2, s2] = [Math.cos(w), Math.sin(w), Math.cos(2 * w), Math.sin(2 * w)]
  const nr = c.b0 + c.b1 * cw + c.b2 * c2
  const ni = -(c.b1 * sw + c.b2 * s2)
  const dr = 1 + c.a1 * cw + c.a2 * c2
  const di = -(c.a1 * sw + c.a2 * s2)
  return 10 * Math.log10((nr * nr + ni * ni) / (dr * dr + di * di))
}

/** the EQ's response in dB at each of `freqs` */
export function eqResponse(slot: FxSlot, freqs: number[], rate = 48000): number[] {
  const out = freqs.map(() => fxValue(slot, 'gain'))
  EQ_BANDS.forEach((b, i) => {
    if (fxValue(slot, `${b}On`) < 0.5) return
    const c = coefs(i, fxValue(slot, `${b}Freq`), fxValue(slot, `${b}Gain`), fxValue(slot, `${b}Q`), rate)
    freqs.forEach((f, k) => (out[k] += magDb(c, f, rate)))
  })
  return out
}

/** a value as shown next to its slider */
export function formatFx(v: number, unit: FxUnit): string {
  switch (unit) {
    case 'db':
      return `${v > 0 ? '+' : ''}${v.toFixed(1)} dB`
    case 'hz':
      return v >= 1000 ? `${(v / 1000).toFixed(v >= 10000 ? 1 : 2)} kHz` : `${Math.round(v)} Hz`
    case 'ms':
      return v >= 1000 ? `${(v / 1000).toFixed(2)} s` : `${v < 10 ? v.toFixed(1) : Math.round(v)} ms`
    case 'ratio':
      return `${v.toFixed(1)}:1`
    case 'pct':
      return `${Math.round(v)} %`
    case 'q':
      return v.toFixed(2)
    case 'on':
      return v >= 0.5 ? 'on' : 'off'
  }
}

// ---------------------------------------------------------------- presets

/** a saved setting of an effect: built-in values, or a plugin's values and state */
export interface FxPreset {
  name: string
  params: Record<string, number>
  state?: string
  /** comes with CueRider (cannot be deleted; `name` is its text key) */
  factory?: boolean
}

/** what presets of a slot are filed under: its kind, or its plugin */
export function presetKey(s: FxSlot): string {
  return s.kind === 'clap' ? `clap:${s.clap?.pluginId ?? ''}` : s.kind
}

/** a few starting points for the built-in effects */
export const FACTORY_PRESETS: Record<string, FxPreset[]> = {
  eq: [
    { name: 'fx.preset.voiceClean', params: { hpOn: 1, hpFreq: 100, p2On: 1, p2Freq: 300, p2Gain: -2, p2Q: 1.2, p4On: 1, p4Freq: 4500, p4Gain: 2, p4Q: 0.8 }, factory: true },
    { name: 'fx.preset.phone', params: { hpOn: 1, hpFreq: 400, hpQ: 1, lpOn: 1, lpFreq: 3200, lpQ: 1, p2On: 1, p2Freq: 1500, p2Gain: 4 }, factory: true },
    { name: 'fx.preset.rumble', params: { hpOn: 1, hpFreq: 80 }, factory: true },
  ],
  comp: [
    { name: 'fx.preset.voiceComp', params: { threshold: -24, ratio: 3, knee: 6, attack: 8, release: 120, makeup: 4 }, factory: true },
    { name: 'fx.preset.musicLight', params: { threshold: -18, ratio: 2, knee: 10, attack: 30, release: 250, makeup: 2, rms: 1 }, factory: true },
  ],
  limiter: [
    { name: 'fx.preset.broadcast', params: { ceiling: -1, release: 50 }, factory: true },
    { name: 'fx.preset.podcast', params: { ceiling: -2, release: 80 }, factory: true },
  ],
  gate: [{ name: 'fx.preset.speechGate', params: { threshold: -45, range: -30, attack: 1, hold: 120, release: 200 }, factory: true }],
  delay: [{ name: 'fx.preset.slapback', params: { time: 110, feedback: 0, mix: 20 }, factory: true }],
}
