/**
 * QLab OSC cue properties that carry values: read them, set them, step them.
 *
 *   /cue/{n}/level                 → main level (dB)
 *   /cue/{n}/level -6              ← main level
 *   /cue/{n}/level {row} {col}     → one crosspoint: row 0 col 0 = main, row 0 col c = output c,
 *   /cue/{n}/level {row} {col} dB  ←   row r col c = file / input channel r → output c (QLab)
 *   /cue/{n}/sliderLevel {s} [dB]     slider 0 = main, s = output s
 *   /cue/{n}/sliderLevels             every slider, main first
 *   /cue/{n}/preWait/+ 1              numeric properties step with /+ and /-
 *
 * Pure: the caller stores the change (Edit mode) and plays the returned `live` values on what
 * the cue has on air, the way a Fade cue would.
 */
import type { Cue, Crosspoints, MediaCueFields, MicCue, TextCue, VideoCue, ContinueMode } from '../types'
import { isMediaCue } from '../types'
import { cueMatrix } from '../model/matrix'
import { geometryOf, type Geometry } from '../model/geometry'

export const COLOR_NAMES: Record<string, string> = {
  '#e5484d': 'red',
  '#f76b15': 'orange',
  '#ffc53d': 'yellow',
  '#46a758': 'green',
  '#12a594': 'teal',
  '#0090ff': 'blue',
  '#8e4ec6': 'purple',
  '#d6409f': 'pink',
  '#8d8d8d': 'grey',
}

export function colorName(hex: string): string {
  return COLOR_NAMES[hex] ?? 'none'
}

/** what a set changes on the instances on air (same meaning as FadeSpec, absolute) */
export interface LiveChange {
  level?: number
  pan?: number
  rate?: number
  opacity?: number
  matrix?: { matrix: Crosspoints; outLevels: number[] }
  /** the picture's geometry changed */
  geometry?: boolean
}

export interface PropContext {
  /** outputs of the bus the cue plays on (its patch) */
  outputs: number
  /** rows of a Mic cue's matrix: its input's channels */
  inputChannels?: number
}

export type Arg = string | number | boolean | null

export const LEVEL_MIN = -60
export const LEVEL_MAX = 12
const CONTINUE: ContinueMode[] = ['none', 'auto-continue', 'auto-follow']

type Routed = (MediaCueFields | MicCue) & Cue

function routed(c: Cue): Routed | null {
  return isMediaCue(c) || c.type === 'mic' ? (c as Routed) : null
}
function visual(c: Cue): VideoCue | TextCue | null {
  return c.type === 'video' || c.type === 'text' ? c : null
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v))
const num = (v: Arg | undefined): number | null => {
  const n = typeof v === 'boolean' ? (v ? 1 : 0) : typeof v === 'string' && v.trim() === '' ? NaN : Number(v)
  return v === null || v === undefined || !Number.isFinite(n) ? null : n
}
const bool = (v: Arg | undefined): boolean => (typeof v === 'string' ? v === 'true' || Number(v) === 1 : !!v)
/** a crosspoint in dB: off at the floor ("-inf" too) */
const xp = (v: Arg | undefined): number | null | undefined => {
  if (typeof v === 'string' && /^-?inf/i.test(v)) return null
  const n = num(v)
  return n === null ? undefined : n <= LEVEL_MIN ? null : Math.min(LEVEL_MAX, n)
}

function matrixOf(c: Routed, ctx: PropContext): Crosspoints {
  const channels = c.type === 'mic' ? (ctx.inputChannels ?? 1) : (c as MediaCueFields).fileChannels
  return cueMatrix({ fileChannels: channels, matrix: c.matrix }, ctx.outputs)
}

/** a property with a slot / row / column, or a whole list: handled apart from the plain ones */
function levelGet(c: Routed, ctx: PropContext, row: number, col: number): number | null | undefined {
  if (row === 0 && col === 0) return c.volume
  if (row === 0) return col <= ctx.outputs ? (c.outLevels[col - 1] ?? 0) : undefined
  const m = matrixOf(c, ctx)
  return row <= m.length && col >= 1 && col <= ctx.outputs ? m[row - 1][col - 1] : undefined
}

function levelSet(c: Routed, ctx: PropContext, row: number, col: number, db: number | null): LiveChange | null {
  if (row === 0 && col === 0) {
    c.volume = clamp(db ?? LEVEL_MIN, LEVEL_MIN, LEVEL_MAX)
    return { level: c.volume }
  }
  if (row === 0) {
    if (col > ctx.outputs) return null
    const levels = Array.from({ length: ctx.outputs }, (_, i) => c.outLevels[i] ?? 0)
    levels[col - 1] = clamp(db ?? LEVEL_MIN, LEVEL_MIN, LEVEL_MAX)
    c.outLevels = levels
  } else {
    const m = matrixOf(c, ctx).map((r) => [...r])
    if (row > m.length || col < 1 || col > ctx.outputs) return null
    m[row - 1][col - 1] = db
    c.matrix = m
  }
  return { matrix: { matrix: matrixOf(c, ctx), outLevels: [...c.outLevels] } }
}

/** the value of a property; undefined = not one this cue has */
export function getCueProp(c: Cue, prop: string, args: Arg[], ctx: PropContext): unknown {
  const r = routed(c)
  const v = visual(c)
  const g = v ? geometryOf(v.geometry) : null
  switch (prop) {
    case 'name':
      return c.name
    case 'number':
      return c.number
    case 'notes':
      return c.notes
    case 'colorName':
      return colorName(c.color)
    case 'flagged':
      return c.flagged
    case 'preWait':
      return c.preWait
    case 'postWait':
      return c.postWait
    case 'continueMode':
      return CONTINUE.indexOf(c.continueMode)
    case 'level':
      if (!r) return undefined
      return args.length >= 2 ? levelGet(r, ctx, num(args[0]) ?? -1, num(args[1]) ?? -1) : r.volume
    case 'sliderLevel': {
      if (!r) return undefined
      const s = num(args[0]) ?? 0
      return levelGet(r, ctx, 0, s)
    }
    case 'sliderLevels':
      return r ? [r.volume, ...Array.from({ length: ctx.outputs }, (_, i) => r.outLevels[i] ?? 0)] : undefined
    case 'pan':
      return r?.pan
    case 'trim':
      return isMediaCue(c) ? c.trim : undefined
    case 'rate':
      return isMediaCue(c) ? c.rate : undefined
    case 'preservePitch':
      return isMediaCue(c) ? c.preservePitch : undefined
    case 'playCount':
      return isMediaCue(c) ? c.playCount : undefined
    case 'infiniteLoop':
      return isMediaCue(c) ? c.playCount === 0 : undefined
    case 'startTime':
      return isMediaCue(c) ? c.startAt : undefined
    case 'endTime':
      return isMediaCue(c) ? c.endAt || c.fileDuration : undefined
    case 'fadeIn':
    case 'fadeOut':
      return 'fadeIn' in c ? (c as MediaCueFields)[prop] : undefined
    case 'duration':
      return c.type === 'wait' || c.type === 'fade' || c.type === 'text' || c.type === 'mic' ? c.duration : isMediaCue(c) ? c.fileDuration : undefined
    case 'opacity':
      return v?.opacity
    case 'text':
      return c.type === 'text' ? c.text : undefined
    case 'translationX':
      return g?.x
    case 'translationY':
      return g?.y
    case 'scaleX':
      return g?.scale
    case 'scaleY':
      return g ? (g.scaleY ?? g.scale) : undefined
    case 'rotation':
    case 'rotationZ':
    case 'rotateZ':
      return g?.rotation
    case 'layer':
      return g?.layer
  }
  return undefined
}

/**
 * sets a property from the message's arguments. Returns what changed on air ({} = nothing to
 * play), or null when the cue has no such property or the value is not valid.
 */
export function setCueProp(c: Cue, prop: string, args: Arg[], ctx: PropContext): LiveChange | null {
  const r = routed(c)
  const v = visual(c)
  const a = args[0]
  const n = num(a)
  const geo = (f: (g: Geometry) => void): LiveChange | null => {
    if (!v || n === null) return null
    const g = geometryOf(v.geometry)
    f(g)
    v.geometry = g
    return { geometry: true }
  }
  switch (prop) {
    case 'name':
      c.name = String(a ?? '')
      return {}
    case 'number':
      c.number = String(a ?? '')
      return {}
    case 'notes':
      c.notes = String(a ?? '')
      return {}
    case 'colorName': {
      const hex = Object.entries(COLOR_NAMES).find(([, name]) => name === String(a).toLowerCase())?.[0]
      if (hex) c.color = hex
      else if (String(a).toLowerCase() === 'none') c.color = ''
      else return null
      return {}
    }
    case 'flagged':
      c.flagged = bool(a)
      return {}
    case 'preWait':
    case 'postWait':
      if (n === null) return null
      c[prop] = Math.max(0, n)
      return {}
    case 'continueMode':
      if (n === null || !CONTINUE[n]) return null
      c.continueMode = CONTINUE[n]
      return {}
    case 'level': {
      if (!r) return null
      if (args.length >= 3) {
        const row = num(args[0])
        const col = num(args[1])
        const db = xp(args[2])
        if (row === null || col === null || row < 0 || col < 0 || db === undefined) return null
        return levelSet(r, ctx, Math.floor(row), Math.floor(col), db)
      }
      const db = xp(a)
      return db === undefined ? null : levelSet(r, ctx, 0, 0, db)
    }
    case 'sliderLevel': {
      if (!r) return null
      const s = num(args[0])
      const db = xp(args[1])
      if (s === null || s < 0 || db === undefined) return null
      return levelSet(r, ctx, 0, Math.floor(s), db)
    }
    case 'pan':
      if (!r || n === null) return null
      r.pan = clamp(n, -1, 1)
      return { pan: r.pan }
    case 'trim':
      if (!isMediaCue(c) || n === null) return null
      c.trim = clamp(n, -24, 12)
      return {}
    case 'rate':
      if (!isMediaCue(c) || n === null || n <= 0) return null
      c.rate = clamp(n, 0.03, 33)
      return { rate: c.rate }
    case 'preservePitch':
      if (!isMediaCue(c)) return null
      c.preservePitch = bool(a)
      return {}
    case 'playCount':
      if (!isMediaCue(c) || n === null) return null
      c.playCount = clamp(Math.floor(n), 1, 999)
      return {}
    case 'infiniteLoop':
      if (!isMediaCue(c)) return null
      c.playCount = bool(a) ? 0 : 1
      return {}
    case 'startTime':
      if (!isMediaCue(c) || n === null) return null
      c.startAt = clamp(n, 0, c.endAt || c.fileDuration || Infinity)
      return {}
    case 'endTime': {
      if (!isMediaCue(c) || n === null) return null
      const end = clamp(n, c.startAt, c.fileDuration || Infinity)
      // the whole file: 0, as the inspector keeps it
      c.endAt = c.fileDuration && end >= c.fileDuration ? 0 : end
      return {}
    }
    case 'fadeIn':
    case 'fadeOut':
      if (!('fadeIn' in c) || n === null) return null
      ;(c as MediaCueFields)[prop] = Math.max(0, n)
      return {}
    case 'duration':
      // QLab: the length of a Wait / Fade cue; here also a Text's and a Mic's (0 = until stopped)
      if (n === null || !(c.type === 'wait' || c.type === 'fade' || c.type === 'text' || c.type === 'mic')) return null
      c.duration = Math.max(0, n)
      return {}
    case 'opacity':
      if (!v || n === null) return null
      v.opacity = clamp(n, 0, 1)
      return { opacity: v.opacity }
    case 'text':
      if (c.type !== 'text') return null
      c.text = String(a ?? '')
      return {}
    case 'translationX':
      return geo((g) => (g.x = clamp(n!, -400, 400)))
    case 'translationY':
      return geo((g) => (g.y = clamp(n!, -400, 400)))
    case 'scaleX':
      return geo((g) => (g.scale = clamp(n!, 0, 20)))
    case 'scaleY':
      return geo((g) => (g.scaleY = clamp(n!, 0, 20)))
    case 'rotation':
    case 'rotationZ':
    case 'rotateZ':
      return geo((g) => (g.rotation = clamp(n!, -3600, 3600)))
    case 'layer':
      return geo((g) => (g.layer = Math.round(clamp(n!, -1000, 1000))))
  }
  return null
}

/** /cue/{n}/{prop}/+ {step} and /- : the arguments that set the stepped value, or null */
export function stepArgs(c: Cue, prop: string, dir: '+' | '-', args: Arg[], ctx: PropContext): Arg[] | null {
  // level / sliderLevel keep their slot arguments in front of the step
  const slot = prop === 'level' && args.length >= 3 ? args.slice(0, 2) : prop === 'sliderLevel' ? args.slice(0, 1) : []
  const step = num(args[slot.length])
  if (step === null) return null
  const cur = getCueProp(c, prop, slot, ctx)
  const base = cur === null ? LEVEL_MIN : typeof cur === 'number' ? cur : null
  if (base === null) return null
  return [...slot, base + (dir === '+' ? step : -step)]
}
