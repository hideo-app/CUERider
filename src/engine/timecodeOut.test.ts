import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { MtcGenerator, TimecodeHandle, type TcGenerator } from './timecodeOut'
import { MtcDecoder, tcToFrames } from './timecode'

beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'performance'] }))
afterEach(() => vi.useRealTimers())

describe('MTC generator', () => {
  it('sends a full frame, then quarter frames a receiver reads back', () => {
    const sent: { bytes: number[]; at: number }[] = []
    const g = new MtcGenerator(25, (bytes, at) => sent.push({ bytes, at }))
    const t0 = performance.now()
    g.run(tcToFrames({ h: 1, m: 0, s: 0, f: 0 }, 25), t0)
    expect(sent[0].bytes[0]).toBe(0xf0)
    vi.advanceTimersByTime(200)
    const qf = sent.filter((s) => s.bytes[0] === 0xf1)
    // 100 quarter frames a second at 25 fps; queued ~100 ms ahead
    expect(qf.length).toBeGreaterThanOrEqual(28)
    expect(qf[4].at - qf[0].at).toBeCloseTo(40, 5)
    const d = new MtcDecoder()
    const frames = qf.map((q) => d.quarter(q.bytes[1])).filter((x) => x !== null)
    expect(frames[0]!.frames).toBe(tcToFrames({ h: 1, m: 0, s: 0, f: 2 }, 25))
    expect(frames[1]!.frames).toBe(tcToFrames({ h: 1, m: 0, s: 0, f: 3 }, 25))
    g.halt(null)
    const n = sent.length
    vi.advanceTimersByTime(200)
    expect(sent.length).toBe(n)
  })
})

describe('Timecode cue', () => {
  function fake() {
    const calls: string[] = []
    const gen: TcGenerator = {
      run: (f) => calls.push(`run ${f}`),
      halt: (f) => calls.push(`halt ${f}`),
      dispose: () => calls.push('dispose'),
    }
    return { calls, gen }
  }

  it('runs from its start, locates on pause and seek, ends after its duration', async () => {
    const { calls, gen } = fake()
    const h = new TimecodeHandle({ start: '00:00:10:00', fps: 25, duration: 5 }, gen)
    let ended = false
    h.onEnded = () => (ended = true)
    await h.start()
    expect(calls).toEqual(['run 250'])
    vi.advanceTimersByTime(1000)
    h.pause()
    expect(calls[1]).toBe('halt 275')
    expect(h.elapsed).toBeCloseTo(1, 3)
    h.seek(2)
    expect(calls[2]).toBe('halt 300')
    h.resume()
    expect(calls[3]).toBe('run 300')
    vi.advanceTimersByTime(3000)
    expect(ended).toBe(true)
    expect(calls.slice(-2)).toEqual(['halt null', 'dispose'])
  })
})
