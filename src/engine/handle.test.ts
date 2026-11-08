import { describe, expect, it } from 'vitest'
import { riddenLevel, type FadeSpec } from './handle'

const ride = (o: Partial<FadeSpec>): FadeSpec => ({ duration: 0.05, curve: 'linear', intensity: 0.5, relative: false, stopWhenDone: false, ride: true, ...o })

describe('riddenLevel', () => {
  it('a ridden level becomes the voice level', () => {
    expect(riddenLevel(-6, ride({ level: -12 }))).toBe(-12)
  })

  it('a relative ride is added to it, up to +12 dB', () => {
    expect(riddenLevel(-6, ride({ relative: true, level: 3 }))).toBe(-3)
    expect(riddenLevel(10, ride({ relative: true, level: 6 }))).toBe(12)
  })

  it('a ride without a level, or a Fade cue, leaves it', () => {
    expect(riddenLevel(-6, ride({ pan: 0.5 }))).toBeUndefined()
    expect(riddenLevel(-6, ride({ level: -20, ride: false }))).toBeUndefined()
  })
})
