import { describe, expect, it } from 'vitest'
import { cleanGeometry, fadeGeometry, geometryOf, isDefaultGeometry } from './geometry'
import { migrateShow } from './migrate'
import { createCue } from './factory'
import type { FadeCue, VideoCue } from '../types'

const nm = (t: string) => t
const names = { cueName: nm, list: 'Main', cart: 'Cart' }

describe('video geometry', () => {
  it('cleans values and drops a geometry that changes nothing', () => {
    expect(cleanGeometry({ x: 0, y: 0, scale: 1, rotation: 0, crop: {}, layer: 0 })).toBeUndefined()
    const g = cleanGeometry({ x: 900, scale: -1, crop: { l: 80, r: 80 }, layer: 3.4 })!
    expect(g.x).toBe(400)
    expect(g.scale).toBe(0)
    expect(g.crop.l + g.crop.r).toBeLessThanOrEqual(99)
    expect(g.layer).toBe(3)
    expect(isDefaultGeometry(geometryOf(undefined))).toBe(true)
  })

  it('fades as the native outputs do (relative: added, scale multiplied)', () => {
    const start = geometryOf({ x: 10, y: 0, scale: 2, rotation: 90, crop: { l: 0, r: 0, t: 0, b: 0 }, layer: 2 })
    const g = fadeGeometry(start, { x: 5, scale: 0.5, rotation: -90 }, true)
    expect([g.x, g.scale, g.scaleY ?? g.scale, g.rotation, g.layer]).toEqual([15, 1, 1, 0, 2])
    const a = fadeGeometry(start, { x: -20, crop: { l: 10, r: 0, t: 0, b: 5 } }, false)
    expect(a.x).toBe(-20)
    expect(a.crop).toEqual({ l: 10, r: 0, t: 0, b: 5 })
    expect(a.scale).toBe(2)
  })

  it('migrates a video geometry and a fade cue without one', () => {
    const v = { ...createCue('video', '1', nm), geometry: { x: 25, y: 25, scale: 0.5, rotation: 0, crop: { l: 0, r: 0, t: 0, b: 0 }, layer: 1 } }
    const f = createCue('fade', '2', nm) as FadeCue
    const old = JSON.parse(JSON.stringify(f))
    delete old.geometry
    delete old.effects
    const show = migrateShow({ app: 'CueRider', version: 3, name: 'x', lists: [{ id: 'l', name: 'L', kind: 'list', cues: [v, old] }], settings: {} }, names)
    const [mv, mf] = show.lists[0].cues as [VideoCue, FadeCue]
    expect(mv.geometry?.scale).toBe(0.5)
    expect(mf.geometry.scale).toEqual({ enabled: false, value: 1 })
    expect(mf.effects).toEqual({ enabled: false, targets: [] })
  })
})
