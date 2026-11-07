import { describe, expect, it } from 'vitest'
import { cueGains, cueMatrix, defaultMatrix, fadeGains, matrixGains, resizeMatrix, routeDb, setOutputs, setRoute, straightRoutes } from './matrix'
import { webGains } from '../engine/voiceChain'

const cue = (over: Partial<{ fileChannels: number; matrix: (number | null)[][]; outLevels: number[] }> = {}) => ({ fileChannels: 2, matrix: [], outLevels: [], ...over })

describe('crosspoint matrix', () => {
  it('has the same defaults as the native engine', () => {
    expect(defaultMatrix(1, 3)).toEqual([[0, 0, 0]])
    expect(defaultMatrix(2, 2)).toEqual([
      [0, null],
      [null, 0],
    ])
    // six channels on two outputs: the front pair
    expect(defaultMatrix(6, 2).map((r) => r.filter((v) => v !== null).length)).toEqual([1, 1, 0, 0, 0, 0])
    // two channels on one output: summed at -6 dB
    expect(defaultMatrix(2, 1)).toEqual([[-6.02], [-6.02]])
  })

  it('keeps what overlaps when the dimensions change', () => {
    const m = resizeMatrix([[-3, null]], 2, 3)
    expect(m).toEqual([
      [-3, null, null],
      [null, 0, null],
    ])
    expect(cueMatrix(cue({ matrix: [[null, -3]] }), 2)).toEqual([
      [null, -3],
      [null, 0],
    ])
  })

  it('leaves the default to the engine until the cue changes something', () => {
    expect(cueGains(cue(), 2)).toBeNull()
    const g = cueGains(cue({ outLevels: [-6, 0] }), 2)!
    expect(g.rows).toBe(2)
    expect(g.gains[0]).toBeCloseTo(0.501, 3)
    expect(g.gains[3]).toBe(1)
  })

  it('multiplies crosspoints by output levels', () => {
    const g = matrixGains([[0, -6]], [-6, 0], 2)
    expect(g.gains[0]).toBeCloseTo(0.501, 3)
    expect(g.gains[1]).toBeCloseTo(0.501, 3)
  })

  it('sizes a fade on the cue it fades', () => {
    const r = { fileChannels: 1, matrix: [], outLevels: [], outputs: 4 }
    const g = fadeGains(r, { matrix: [[null, 0]], outLevels: [] })
    expect(g.rows).toBe(1)
    // the outputs the fade does not cover keep the default (mono: every output)
    expect(g.gains).toEqual([0, 1, 1, 1])
  })

  it('plays a single output on both sides of the Web Audio engine', () => {
    expect(webGains(matrixGains([[0], [0]], [], 1))).toEqual([1, 1, 1, 1])
    expect(webGains(matrixGains([[0, null]], [], 2))).toEqual([1, 0, 0, 0])
  })
})

describe('patch routing', () => {
  it('edits crosspoints and drops those of removed outputs', () => {
    const p = { outputs: 4, routes: straightRoutes(4, 2) }
    expect(routeDb(p, 3, 5)).toBe(0)
    setRoute(p, 0, 7, -3)
    setRoute(p, 1, 3, null)
    expect(routeDb(p, 0, 7)).toBe(-3)
    expect(routeDb(p, 1, 3)).toBeNull()
    setOutputs(p, 2)
    expect(p.routes).toEqual([
      { out: 0, ch: 2, db: 0 },
      { out: 0, ch: 7, db: -3 },
    ])
  })
})

import { gangLevels } from './matrix'

describe('gangs', () => {
  it('move the levels of a gang together, each in range', () => {
    expect(gangLevels([0, -3, -58, 0], ['A', 'A', 'A', ''], 0, -6)).toEqual([-6, -9, -60, 0])
    expect(gangLevels([0, 0], ['', ''], 1, 4)).toEqual([0, 4])
    expect(gangLevels([0, 0], undefined, 0, 2)).toEqual([2, 0])
  })
})
