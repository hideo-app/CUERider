/**
 * Crosspoint matrices, as in QLab (pure, testable):
 * - a media cue sends the channels of its file to its outputs (`MediaCueFields.matrix`,
 *   plus a level per output)
 * - the bus's audio patch sends those outputs to channels of a device (`AudioPatch.routes`)
 * Same default rules as the native engine (src-tauri/src/audio/matrix.rs).
 */
import { MAX_OUTPUTS, type AudioPatch, type Crosspoints, type MediaCueFields, type PatchRoute } from '../types'

/** dB below this is treated as off (the engines' silence) */
export const MATRIX_FLOOR = -60

export function dbToGain(db: number | null | undefined): number {
  if (db == null || !Number.isFinite(db) || db <= MATRIX_FLOOR) return 0
  return Math.pow(10, db / 20)
}

const clampCount = (n: number) => Math.min(MAX_OUTPUTS, Math.max(1, Math.round(n) || 1))

/**
 * the matrix of a cue that has none of its own: a mono file on every output; otherwise
 * channel n on output n; on a single output the first two channels summed (-6 dB each)
 */
export function defaultMatrix(channels: number, outputs: number): Crosspoints {
  const ch = clampCount(channels)
  const outs = clampCount(outputs)
  return Array.from({ length: ch }, (_, r) =>
    Array.from({ length: outs }, (_, c) => {
      if (ch === 1) return 0
      if (outs === 1) return r < 2 ? -6.02 : null
      return r === c ? 0 : null
    }),
  )
}

/** rows of a cue's matrix: its file's channels (stereo until they are known) */
export function cueChannels(c: Pick<MediaCueFields, 'fileChannels'>): number {
  return clampCount(c.fileChannels || 2)
}

/** `m` brought to rows × cols: kept where it overlaps, the default elsewhere */
export function resizeMatrix(m: Crosspoints, rows: number, cols: number): Crosspoints {
  const def = defaultMatrix(rows, cols)
  return def.map((row, r) => row.map((v, c) => (r < m.length && c < (m[r]?.length ?? 0) ? (m[r][c] ?? null) : v)))
}

/** the matrix a cue plays with on `outputs` outputs (its own, or the default) */
export function cueMatrix(c: Pick<MediaCueFields, 'fileChannels' | 'matrix'>, outputs: number): Crosspoints {
  const rows = cueChannels(c)
  return c.matrix.length ? resizeMatrix(c.matrix, rows, clampCount(outputs)) : defaultMatrix(rows, outputs)
}

/**
 * output `c` set to `v` dB: the outputs in its gang (same letter, QLab) move by as much,
 * each kept in -60…+12
 */
export function gangLevels(levels: number[], gangs: string[] | undefined, c: number, v: number): number[] {
  const out = [...levels]
  const delta = v - (out[c] ?? 0)
  const g = gangs?.[c]?.trim()
  out[c] = v
  if (!g || !delta) return out
  for (let i = 0; i < out.length; i++) if (i !== c && gangs?.[i]?.trim() === g) out[i] = Math.max(MATRIX_FLOOR, Math.min(12, (out[i] ?? 0) + delta))
  return out
}

/** level of cue output `o` in dB */
export function outLevel(c: Pick<MediaCueFields, 'outLevels'>, o: number): number {
  return c.outLevels[o] ?? 0
}

/** the cue keeps the default matrix and every output at 0 dB */
export function isDefaultRouting(c: Pick<MediaCueFields, 'matrix' | 'outLevels'>): boolean {
  return !c.matrix.length && c.outLevels.every((l) => l === 0)
}

/** linear gains as the native engine takes them (row-major) */
export interface MatrixGains {
  rows: number
  cols: number
  gains: number[]
}

/** crosspoints × output levels as linear gains */
export function matrixGains(m: Crosspoints, outLevels: number[], outputs: number): MatrixGains {
  const cols = clampCount(outputs)
  const rows = Math.max(1, m.length)
  const gains: number[] = []
  for (let r = 0; r < rows; r++) for (let c = 0; c < cols; c++) gains.push(dbToGain(m[r]?.[c]) * dbToGain(outLevels[c] ?? 0))
  return { rows, cols, gains }
}

/**
 * what the engine plays a cue with on `outputs` outputs; null = the engine's default (it
 * follows the real channel count of the file, also when it was not detected yet)
 */
export function cueGains(c: Pick<MediaCueFields, 'fileChannels' | 'matrix' | 'outLevels'>, outputs: number): MatrixGains | null {
  if (isDefaultRouting(c)) return null
  return matrixGains(cueMatrix(c, outputs), c.outLevels, outputs)
}

/**
 * a stereo pair of a 2-output mix seen by the Web Audio engine (it plays two channels):
 * gains [L→L, L→R, R→L, R→R] from the first two rows and outputs
 */
export function stereoGains(c: Pick<MediaCueFields, 'fileChannels' | 'matrix' | 'outLevels'>, outputs: number): [number, number, number, number] {
  return stereoOf(matrixGains(cueMatrix(c, outputs), c.outLevels, outputs))
}

/** what a playing cue needs to route its sound: its matrix and the outputs of its bus's patch */
export interface CueRouting {
  fileChannels: number
  matrix: Crosspoints
  outLevels: number[]
  outputs: number
}

/** a Fade cue's matrix target on a cue playing with `r` (its dimensions win) */
export function fadeGains(r: CueRouting, to: { matrix: Crosspoints; outLevels: number[] }): MatrixGains {
  const m = to.matrix.length ? resizeMatrix(to.matrix, cueChannels(r), r.outputs) : cueMatrix(r, r.outputs)
  return matrixGains(m, to.outLevels, r.outputs)
}

/** stereo gains [L→L, L→R, R→L, R→R] of a matrix as linear gains (Web Audio engine) */
export function stereoOf(m: MatrixGains): [number, number, number, number] {
  const g = (r: number, c: number) => (r < m.rows && c < m.cols ? m.gains[r * m.cols + c] : 0)
  return m.rows === 1 ? [g(0, 0), g(0, 1), 0, 0] : [g(0, 0), g(0, 1), g(1, 0), g(1, 1)]
}

// ---------- patches ----------

/** cue outputs 1…n on device channels from `start` (n = 1: one channel) */
export function straightRoutes(outputs: number, start = 0): PatchRoute[] {
  return Array.from({ length: clampCount(outputs) }, (_, i) => ({ out: i, ch: start + i, db: 0 }))
}

/** the crosspoint of a patch (null = off) */
export function routeDb(p: Pick<AudioPatch, 'routes'>, out: number, ch: number): number | null {
  return p.routes.find((r) => r.out === out && r.ch === ch)?.db ?? null
}

/** sets / clears a crosspoint of a patch */
export function setRoute(p: Pick<AudioPatch, 'routes'>, out: number, ch: number, db: number | null) {
  const i = p.routes.findIndex((r) => r.out === out && r.ch === ch)
  if (db == null || db <= MATRIX_FLOOR) {
    if (i >= 0) p.routes.splice(i, 1)
  } else if (i >= 0) p.routes[i].db = db
  else p.routes.push({ out, ch, db })
}

/** a new number of outputs: crosspoints of outputs that are gone go too */
export function setOutputs(p: Pick<AudioPatch, 'routes' | 'outputs'>, n: number) {
  p.outputs = clampCount(n)
  p.routes = p.routes.filter((r) => r.out < p.outputs)
}

/** device channels a patch reaches (at least `min`) */
export function patchChannels(p: Pick<AudioPatch, 'routes'>, min = 0): number {
  return p.routes.reduce((n, r) => Math.max(n, r.ch + 1), min)
}
