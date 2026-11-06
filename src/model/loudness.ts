/** Loudness normalization (EBU R128) through the trim of media cues. */
import type { MediaCue } from '../types'

/** what a measurement depends on: the file and the trimmed part */
export function loudnessKey(c: Pick<MediaCue, 'file' | 'startAt' | 'endAt'>): string {
  return `${c.file}|${c.startAt}|${c.endAt}`
}

/** the cue's measurement, if it is still valid for its file and trim points */
export function currentLoudness(c: MediaCue): { lufs: number | null; peak: number | null } | null {
  return c.loudness && c.loudness.key === loudnessKey(c) ? c.loudness : null
}

/** never push the sample peak above this (dBFS) */
export const PEAK_CEILING = -1
export const TRIM_MIN = -24
export const TRIM_MAX = 12

export type NormalizeResult = { trim: number; limited: boolean } | null

/**
 * the trim that brings the cue to `target` LUFS, kept within the trim range and below
 * the peak ceiling; null when there is no valid measurement (or the file is silent)
 */
export function normalizedTrim(c: MediaCue, target: number): NormalizeResult {
  const m = currentLoudness(c)
  if (!m || m.lufs === null) return null
  let trim = target - m.lufs
  let limited = false
  if (m.peak !== null && m.peak + trim > PEAK_CEILING) {
    trim = PEAK_CEILING - m.peak
    limited = true
  }
  if (trim > TRIM_MAX || trim < TRIM_MIN) {
    trim = Math.min(TRIM_MAX, Math.max(TRIM_MIN, trim))
    limited = true
  }
  return { trim: Math.round(trim * 10) / 10, limited }
}
