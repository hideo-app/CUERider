import { describe, expect, it } from 'vitest'
import { getCueProp, setCueProp, stepArgs } from './oscProps'
import { createCue } from '../model/factory'
import type { AudioCue, TextCue, WaitCue } from '../types'

const ctx = { outputs: 2 }
const audio = () => {
  const c = createCue('audio', '1', () => 'a') as AudioCue
  c.fileChannels = 2
  c.fileDuration = 120
  return c
}

describe('OSC cue properties', () => {
  it('sets the main level and plays it on air', () => {
    const c = audio()
    expect(setCueProp(c, 'level', [-6], ctx)).toEqual({ level: -6 })
    expect(c.volume).toBe(-6)
    expect(getCueProp(c, 'level', [], ctx)).toBe(-6)
    // clamped to the fader's range
    setCueProp(c, 'level', [40], ctx)
    expect(c.volume).toBe(12)
  })

  it('addresses output levels and crosspoints with row / column (QLab)', () => {
    const c = audio()
    expect(setCueProp(c, 'level', [0, 0, -3], ctx)).toEqual({ level: -3 })
    const out = setCueProp(c, 'level', [0, 2, -10], ctx)
    expect(c.outLevels).toEqual([0, -10])
    expect(out?.matrix?.outLevels).toEqual([0, -10])
    expect(getCueProp(c, 'level', [0, 2], ctx)).toBe(-10)
    // right channel into output 1, left one off ("-inf")
    setCueProp(c, 'level', [2, 1, -6], ctx)
    setCueProp(c, 'level', [1, 1, '-inf'], ctx)
    expect(c.matrix).toEqual([
      [null, null],
      [-6, 0],
    ])
    expect(getCueProp(c, 'level', [2, 1], ctx)).toBe(-6)
    // out of the matrix
    expect(setCueProp(c, 'level', [3, 1, 0], ctx)).toBeNull()
    expect(setCueProp(c, 'level', [0, 3, 0], ctx)).toBeNull()
  })

  it('reads and sets sliders, main first', () => {
    const c = audio()
    setCueProp(c, 'sliderLevel', [1, -4], ctx)
    setCueProp(c, 'sliderLevel', [0, -2], ctx)
    expect(getCueProp(c, 'sliderLevels', [], ctx)).toEqual([-2, -4, 0])
    expect(getCueProp(c, 'sliderLevel', [1], ctx)).toBe(-4)
  })

  it('steps numeric properties with /+ and /-', () => {
    const c = audio()
    c.preWait = 1
    expect(stepArgs(c, 'preWait', '+', [0.5], ctx)).toEqual([1.5])
    c.volume = -6
    expect(stepArgs(c, 'level', '-', [3], ctx)).toEqual([-9])
    expect(stepArgs(c, 'sliderLevel', '+', [1, 2], ctx)).toEqual([1, 2])
    expect(stepArgs(c, 'level', '+', [0, 1, 1], ctx)).toEqual([0, 1, 1])
    expect(stepArgs(c, 'name', '+', [1], ctx)).toBeNull()
  })

  it('keeps media times inside the file', () => {
    const c = audio()
    setCueProp(c, 'endTime', [90], ctx)
    setCueProp(c, 'startTime', [100], ctx)
    expect([c.startAt, c.endAt]).toEqual([90, 90])
    setCueProp(c, 'startTime', [0], ctx)
    setCueProp(c, 'endTime', [500], ctx)
    expect(c.endAt).toBe(0)
    expect(getCueProp(c, 'endTime', [], ctx)).toBe(120)
    expect(setCueProp(c, 'rate', [2], ctx)).toEqual({ rate: 2 })
    expect(setCueProp(c, 'rate', [0], ctx)).toBeNull()
    setCueProp(c, 'infiniteLoop', [1], ctx)
    expect(c.playCount).toBe(0)
  })

  it('sets the picture of a text and the duration of a wait', () => {
    const t = createCue('text', '2', () => 't') as TextCue
    expect(setCueProp(t, 'translationX', [25], ctx)).toEqual({ geometry: true })
    setCueProp(t, 'scaleY', [0.5], ctx)
    expect(t.geometry).toMatchObject({ x: 25, scale: 1, scaleY: 0.5 })
    expect(setCueProp(t, 'opacity', [3], ctx)).toEqual({ opacity: 1 })
    setCueProp(t, 'text', ['Hello'], ctx)
    expect(t.text).toBe('Hello')
    // a text has no level
    expect(setCueProp(t, 'level', [-6], ctx)).toBeNull()

    const w = createCue('wait', '3', () => 'w') as WaitCue
    setCueProp(w, 'duration', [4], ctx)
    expect(getCueProp(w, 'duration', [], ctx)).toBe(4)
    expect(setCueProp(w, 'continueMode', [2], ctx)).toEqual({})
    expect(w.continueMode).toBe('auto-follow')
    expect(setCueProp(w, 'colorName', ['green'], ctx)).toEqual({})
    expect(getCueProp(w, 'colorName', [], ctx)).toBe('green')
    expect(setCueProp(w, 'colorName', ['mauve'], ctx)).toBeNull()
  })
})
