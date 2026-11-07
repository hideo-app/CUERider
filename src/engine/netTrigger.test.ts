import { describe, expect, it } from 'vitest'
import { learnedTrigger, networkMatches } from './netTrigger'
import type { NetworkTrigger } from '../types'

const osc = (address: string, args = ''): NetworkTrigger => ({ enabled: true, kind: 'osc', address, args })

describe('network triggers', () => {
  it('match an OSC address, with any arguments unless some are given', () => {
    expect(networkMatches(osc('/jingle'), { address: '/jingle', args: [1] })).toBe(true)
    expect(networkMatches(osc('/jingle'), { address: '/jingle/2', args: [] })).toBe(false)
    expect(networkMatches(osc('/fader', '1 on'), { address: '/fader', args: [1.0, 'on'] })).toBe(true)
    expect(networkMatches(osc('/fader', '1 on'), { address: '/fader', args: [0, 'on'] })).toBe(false)
    expect(networkMatches(osc('/fader', '1'), { address: '/fader', args: [1, 2] })).toBe(false)
    expect(networkMatches({ ...osc('/jingle'), enabled: false }, { address: '/jingle', args: [] })).toBe(false)
    expect(networkMatches(osc(''), { address: '', args: [] })).toBe(false)
  })

  it('match a plain UDP text, never an OSC message', () => {
    const t: NetworkTrigger = { enabled: true, kind: 'udp', address: 'GR START', args: '' }
    expect(networkMatches(t, { address: '', args: [], text: 'GR START\n' })).toBe(true)
    expect(networkMatches(t, { address: 'GR START', args: [] })).toBe(false)
    expect(networkMatches(osc('/a'), { address: '/a', args: [], text: '/a' })).toBe(false)
  })

  it('learn the last message', () => {
    expect(learnedTrigger({ address: '/x', args: [1, 'two words', ''] })).toEqual({ kind: 'osc', address: '/x', args: '1 "two words" ""' })
    expect(learnedTrigger({ address: '', args: [], text: ' GO ' })).toEqual({ kind: 'udp', address: 'GO', args: '' })
    // what is learned matches again
    const t = { enabled: true, ...learnedTrigger({ address: '/x', args: [1, 'two words'] }) }
    expect(networkMatches(t, { address: '/x', args: [1, 'two words'] })).toBe(true)
  })
})
