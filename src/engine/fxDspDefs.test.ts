import { describe, expect, it } from 'vitest'
import { fxDspModule } from './fxDsp'
import { coefs, FX_PARAMS } from '../model/effects'

// the Web Audio worklet keeps its own copy of the built-in effects' parameters and EQ maths
// (it must stand alone): they stay the same as the model's, which the UI and the native
// engine follow
const M = fxDspModule()

describe('built-in effects: worklet copy = model', () => {
  it('same parameters, order and defaults', () => {
    for (const [kind, params] of Object.entries(FX_PARAMS)) {
      const def = M.defs[kind]
      expect(def, kind).toBeTruthy()
      expect(def[0], kind).toEqual(params.map((p) => p.key))
      expect(def[1], kind).toEqual(params.map((p) => p.def))
    }
    expect(Object.keys(M.defs).sort()).toEqual(Object.keys(FX_PARAMS).sort())
  })

  it('same EQ coefficients', () => {
    for (let band = 0; band < 8; band++)
      for (const [freq, gain, q] of [[50, 6, 0.7], [1000, -12, 2], [12000, 3, 0.4], [30000, 0, 18]]) {
        const a = M.design(band, freq, gain, q, 48000)
        const c = coefs(band, freq, gain, q, 48000)
        const b = [c.b0, c.b1, c.b2, c.a1, c.a2]
        a.forEach((v, i) => expect(v).toBeCloseTo(b[i], 12))
      }
  })
})
