import { describe, expect, it } from 'vitest'
import { gainCurve, shape } from './curves'

describe('fade curves', () => {
  it('start and end exactly at the requested values', () => {
    for (const k of ['scurve', 'linear', 'parametric'] as const) {
      const c = gainCurve(1, 0, k)
      expect(c[0]).toBe(1)
      expect(c[c.length - 1]).toBe(0)
      // monotonic fade-out
      for (let i = 1; i < c.length; i++) expect(c[i]).toBeLessThanOrEqual(c[i - 1] + 1e-6)
    }
  })

  it('parametric at 0.5 is equal power (constant power at the crossing)', () => {
    const t = 0.5
    const out = 1 - shape('parametric', t, false)
    const inn = shape('parametric', t, true)
    expect(out * out + inn * inn).toBeCloseTo(1, 5)
  })

  it('linear is a straight line', () => {
    const c = gainCurve(0, 1, 'linear', 0.5, 5)
    expect(Array.from(c)).toEqual([0, 0.25, 0.5, 0.75, 1])
  })
})
