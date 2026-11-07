import { describe, expect, it } from 'vitest'
import { cleanEnvelope, envelopeDb } from './envelope'

describe('level envelope', () => {
  it('is flat outside its points and straight between them', () => {
    const e = [
      { t: 1, db: 0 },
      { t: 3, db: -12 },
    ]
    expect(envelopeDb(undefined, 5)).toBe(0)
    expect(envelopeDb(e, 0)).toBe(0)
    expect(envelopeDb(e, 2)).toBe(-6)
    expect(envelopeDb(e, 9)).toBe(-12)
  })

  it('keeps points in order and in range', () => {
    expect(cleanEnvelope([{ t: 4, db: -99 }, { t: -1, db: 20 }, { t: NaN, db: 0 }])).toEqual([
      { t: 0, db: 12 },
      { t: 4, db: -60 },
    ])
  })
})
