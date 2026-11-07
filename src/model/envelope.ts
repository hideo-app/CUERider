// Level envelope of a media cue: dB added along its play time (see MediaCueFields.envelope;
// the desktop engine does the same in src-tauri/src/audio/mixer.rs, `envelope_gain`).
import type { EnvelopePoint } from '../types'

/** dB of the envelope at `t` cue seconds: straight lines between points, flat outside; 0 without */
export function envelopeDb(points: EnvelopePoint[] | undefined, t: number): number {
  if (!points?.length) return 0
  const first = points[0]
  const last = points[points.length - 1]
  if (t <= first.t) return first.db
  if (t >= last.t) return last.db
  const i = points.findIndex((p) => p.t > t)
  const a = points[i - 1]
  const b = points[i]
  return b.t > a.t ? a.db + ((b.db - a.db) * (t - a.t)) / (b.t - a.t) : b.db
}

/** the points in time order, values in range (dB -60…+12, time ≥ 0) */
export function cleanEnvelope(points: EnvelopePoint[] | undefined): EnvelopePoint[] {
  return (points ?? [])
    .filter((p) => Number.isFinite(p.t) && Number.isFinite(p.db))
    .map((p) => ({ t: Math.max(0, p.t), db: Math.max(-60, Math.min(12, p.db)) }))
    .sort((a, b) => a.t - b.t)
}
