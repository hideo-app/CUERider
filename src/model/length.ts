// How long a cue's action runs (seconds), as the cue list shows it.
import type { Cue } from '../types'
import { isMediaCue, mediaLength } from '../types'

/** MIDI kinds that stay on until stopped when held */
const HOLDABLE = ['noteOn', 'cc']

/** the action's length (0 = instant or not known) */
export function cueLength(c: Cue): number {
  if (isMediaCue(c)) {
    const once = mediaLength(c)
    return c.playCount > 1 ? once * c.playCount : once
  }
  if (c.type === 'fade' || c.type === 'wait' || c.type === 'text') return c.duration
  if (c.type === 'midi' && c.kind === 'file') return c.fileDuration
  if (c.type === 'midi' && c.hold && HOLDABLE.includes(c.kind)) return c.duration
  if (c.type === 'timecode' || c.type === 'mic') return c.duration
  if (c.type === 'stop') return c.fadeTime
  return 0
}

/** runs until stopped (endless loop, untimed title, held MIDI, Mic…) */
export function cueEndless(c: Cue): boolean {
  return (
    (isMediaCue(c) && (c.playCount === 0 || c.slices.some((s) => s.playCount < 0) || c.firstSlicePlayCount < 0)) ||
    (c.type === 'text' && c.duration === 0) ||
    (c.type === 'midi' && c.hold && HOLDABLE.includes(c.kind) && c.duration === 0) ||
    ((c.type === 'timecode' || c.type === 'mic') && c.duration === 0)
  )
}
