import { describe, expect, it } from 'vitest'
import type { AudioCue } from '../types'
import { createCue } from './factory'
import { currentLoudness, loudnessKey, normalizedTrim } from './loudness'

function cue(lufs: number | null, peak: number | null, extra: Partial<AudioCue> = {}): AudioCue {
  const c = createCue('audio', '1', () => 'a') as AudioCue
  Object.assign(c, { file: 'C:\a.wav', ...extra })
  c.loudness = { lufs, peak, key: loudnessKey(c) }
  return c
}

describe('loudness normalization', () => {
  it('sets the trim that reaches the target', () => {
    expect(normalizedTrim(cue(-14.3, -6), -23)).toEqual({ trim: -8.7, limited: false })
    expect(normalizedTrim(cue(-30, -12), -23)).toEqual({ trim: 7, limited: false })
  })

  it('keeps the peak below -1 dBFS', () => {
    expect(normalizedTrim(cue(-30, -3), -23)).toEqual({ trim: 2, limited: true })
  })

  it('stays within the trim range', () => {
    expect(normalizedTrim(cue(-60, -40), -16)).toEqual({ trim: 12, limited: true })
    expect(normalizedTrim(cue(0, 0), -30)).toEqual({ trim: -24, limited: true })
  })

  it('needs a measurement that matches the file and trim points', () => {
    const c = cue(-20, -3)
    expect(currentLoudness(c)).not.toBeNull()
    c.startAt = 2
    expect(currentLoudness(c)).toBeNull()
    expect(normalizedTrim(c, -23)).toBeNull()
    expect(normalizedTrim(cue(null, null), -23)).toBeNull()
  })
})
