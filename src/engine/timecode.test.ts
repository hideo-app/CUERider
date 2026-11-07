import { describe, expect, it } from 'vitest'
import { dueTimecodeCues, formatTc, framesToTc, fullFrame, MtcDecoder, parseTc, quarterFrames, tcToFrames, type TcFps } from './timecode'

describe('timecode', () => {
  it('converts both ways at every rate', () => {
    for (const fps of [24, 25, 29.97, 30] as TcFps[]) {
      for (const n of [0, 1, 1799, 1800, 17982, 107891, 107892, 2000003]) {
        expect(tcToFrames(framesToTc(n, fps), fps)).toBe(n)
      }
    }
  })

  it('drops two labels a minute at 29.97 except every tenth', () => {
    // 00:01:00;02 follows 00:00:59;29
    expect(formatTc(framesToTc(1800, 29.97), 29.97)).toBe('00:01:00;02')
    expect(formatTc(framesToTc(1799, 29.97), 29.97)).toBe('00:00:59;29')
    expect(formatTc(framesToTc(17982, 29.97), 29.97)).toBe('00:10:00;00')
    expect(tcToFrames({ h: 1, m: 0, s: 0, f: 0 }, 29.97)).toBe(107892)
    // a dropped label is read as the next one
    expect(parseTc('00:01:00:00', 29.97)).toEqual({ h: 0, m: 1, s: 0, f: 2 })
  })

  it('parses what people type', () => {
    expect(parseTc('1:02:03:04', 25)).toEqual({ h: 1, m: 2, s: 3, f: 4 })
    expect(parseTc('10:00', 25)).toEqual({ h: 10, m: 0, s: 0, f: 0 })
    expect(parseTc('00:00:00:25', 25)).toBeNull()
    expect(parseTc('x', 25)).toBeNull()
  })

  it('decodes the quarter frames it encodes, two frames on', () => {
    for (const fps of [24, 25, 29.97, 30] as TcFps[]) {
      const tc = { h: 13, m: 45, s: 7, f: 10 }
      const d = new MtcDecoder()
      const out = quarterFrames(tc, fps).map(([, data]) => d.quarter(data))
      const last = out[7]!
      expect(last.fps).toBe(fps)
      expect(last.frames).toBe(tcToFrames(tc, fps) + 2)
      expect(last.locate).toBe(false)
      // the next set: a frame is reported halfway through it
      const next = framesToTc(tcToFrames(tc, fps) + 2, fps)
      const half = quarterFrames(next, fps).slice(0, 4).map(([, data]) => d.quarter(data))
      expect(half[3]?.frames).toBe(tcToFrames(tc, fps) + 3)
    }
  })

  it('ignores a set out of order and reads a full-frame locate', () => {
    const d = new MtcDecoder()
    const q = quarterFrames({ h: 1, m: 0, s: 0, f: 0 }, 25)
    expect([...q].reverse().map(([, data]) => d.quarter(data)).every((x) => x === null)).toBe(true)
    const f = d.sysex(fullFrame({ h: 2, m: 3, s: 4, f: 5 }, 30))!
    expect(f).toEqual({ frames: tcToFrames({ h: 2, m: 3, s: 4, f: 5 }, 30), fps: 30, locate: true })
  })

  it('starts the cues the timecode runs over, not those it jumps over', () => {
    const cues = [{ frames: 100 }, { frames: 101 }, { frames: 200 }]
    expect(dueTimecodeCues(98, 100, cues, 25)).toEqual([{ frames: 100 }])
    expect(dueTimecodeCues(100, 101, cues, 25)).toEqual([{ frames: 101 }])
    // a locate forwards / backwards, or the first frame heard
    expect(dueTimecodeCues(101, 250, cues, 25)).toEqual([])
    expect(dueTimecodeCues(250, 99, cues, 25)).toEqual([])
    expect(dueTimecodeCues(null, 100, cues, 25)).toEqual([])
  })
})

import { ltcFrames } from './timecodeIn'

describe('LTC in', () => {
  it('turns an engine frame into a frame count at its rate', () => {
    expect(ltcFrames({ h: 1, m: 0, s: 0, f: 5, fps: 25 })).toEqual({ frames: 25 * 3600 + 5, fps: 25 })
    expect(ltcFrames({ h: 0, m: 1, s: 0, f: 2, fps: 29.97 })).toEqual({ frames: 1800, fps: 29.97 })
  })
})
