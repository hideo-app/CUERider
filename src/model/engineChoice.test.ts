import { describe, expect, it } from 'vitest'
import { keepsPitchAtRate, playsNative } from './engineChoice'

const cue = (over: Partial<{ type: 'audio' | 'video'; file: string; preservePitch: boolean; rate: number }> = {}) => ({ type: 'audio' as const, file: 'C:/a.wav', preservePitch: false, rate: 1, ...over })

describe('engine choice', () => {
  it('local audio plays native, in the desktop app only', () => {
    expect(playsNative(cue(), true)).toBe(true)
    expect(playsNative(cue(), false)).toBe(false)
  })
  it('URLs and pitch-keeping speed changes play in Web Audio', () => {
    for (const file of ['https://x/a.mp3', 'blob:abc', 'data:audio/wav;base64,', 'asset://a', '']) expect(playsNative(cue({ file }), true)).toBe(false)
    expect(playsNative(cue({ preservePitch: true, rate: 1.1 }), true)).toBe(false)
    expect(playsNative(cue({ preservePitch: true, rate: 1 }), true)).toBe(true)
    expect(playsNative(cue({ preservePitch: false, rate: 1.1 }), true)).toBe(true)
  })
  it("a video's sound plays native from MP4 / QuickTime only", () => {
    expect(playsNative(cue({ type: 'video', file: 'C:/v.MP4' }), true)).toBe(true)
    expect(playsNative(cue({ type: 'video', file: 'C:/v.webm' }), true)).toBe(false)
  })
  it('a missing rate counts as 1', () => {
    expect(keepsPitchAtRate({ preservePitch: true, rate: 0 })).toBe(false)
  })
})
