import { describe, expect, it } from 'vitest'
import { cssEasing, gainCurve, shape } from './curves'
import { fadeGeometry, geometryOf, setAll } from '../model/geometry'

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

describe('picture fades', () => {
  it('a linear curve stays linear; others become an easing', () => {
    expect(cssEasing('linear')).toBe('linear')
    expect(cssEasing(undefined)).toBe('linear')
    // no CSS in the test runner: the closest built-in easing
    expect(cssEasing('scurve')).toBe('ease-in-out')
  })

  it('an edit on air sets every part, the layer at once', () => {
    const g = geometryOf({ x: 10, y: -5, scale: 0.5, rotation: 30, crop: { l: 5, r: 0, t: 0, b: 0 }, layer: 4 })
    const back = fadeGeometry(geometryOf(undefined), setAll(g), false)
    expect(back).toEqual({ ...g, scaleY: 0.5 })
  })
})
