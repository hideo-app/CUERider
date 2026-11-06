import { describe, expect, it } from 'vitest'
import { nextFreeNumber, renumber } from './numbering'

describe('numbering', () => {
  it('continues after the previous cue', () => {
    expect(nextFreeNumber(new Set(['1', '2']), '2')).toBe('3')
    expect(nextFreeNumber(new Set(), undefined)).toBe('1')
  })

  it('fills a gap, then uses decimals', () => {
    expect(nextFreeNumber(new Set(['1', '5']), '1', '5')).toBe('2')
    expect(nextFreeNumber(new Set(['2', '3']), '2', '3')).toBe('2.5')
    expect(nextFreeNumber(new Set(['2', '2.5', '3']), '2', '2.5')).toBe('2.1')
  })

  it('never reuses a number used elsewhere in the workspace', () => {
    expect(nextFreeNumber(new Set(['1', '2', '3']), '1')).toBe('4')
  })

  it('skips numbers kept by other cues when renumbering', () => {
    expect(renumber(['a', 'b', 'c'], new Set(['2']), 1, 1)).toEqual(['1', '3', '4'])
    expect(renumber(['a', 'b'], new Set(), 10, 10)).toEqual(['10', '20'])
    expect(renumber(['a', 'b', 'c'], new Set(), 1, 0.1)).toEqual(['1', '1.1', '1.2'])
  })
})
