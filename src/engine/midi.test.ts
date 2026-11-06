import { describe, expect, it } from 'vitest'
import { canHold, midiCueBytes, parseMidi } from './midi'

describe('MIDI output', () => {
  it('builds the bytes of each message, channel 1–16', () => {
    expect(midiCueBytes({ kind: 'noteOn', channel: 1, data1: 60, data2: 127 })).toEqual([0x90, 60, 127])
    expect(midiCueBytes({ kind: 'noteOff', channel: 16, data1: 60, data2: 0 })).toEqual([0x8f, 60, 0])
    expect(midiCueBytes({ kind: 'cc', channel: 2, data1: 7, data2: 100 })).toEqual([0xb1, 7, 100])
    expect(midiCueBytes({ kind: 'pc', channel: 3, data1: 5, data2: 99 })).toEqual([0xc2, 5])
  })

  it('clamps out-of-range values', () => {
    expect(midiCueBytes({ kind: 'cc', channel: 40, data1: 300, data2: -4 })).toEqual([0xbf, 127, 0])
    expect(midiCueBytes({ kind: 'noteOn', channel: 0, data1: 60.6, data2: NaN })).toEqual([0x90, 61, 0])
  })

  it('releases a held Note On / CC, nothing for the others', () => {
    expect(midiCueBytes({ kind: 'noteOn', channel: 5, data1: 64, data2: 90 }, true)).toEqual([0x84, 64, 0])
    expect(midiCueBytes({ kind: 'cc', channel: 1, data1: 11, data2: 127 }, true)).toEqual([0xb0, 11, 0])
    expect(midiCueBytes({ kind: 'pc', channel: 1, data1: 1, data2: 0 }, true)).toEqual([])
    expect([canHold('noteOn'), canHold('cc'), canHold('pc'), canHold('noteOff')]).toEqual([true, true, false, false])
  })

  it('round-trips with the input parser', () => {
    const m = parseMidi(Uint8Array.from(midiCueBytes({ kind: 'cc', channel: 9, data1: 20, data2: 64 })))
    expect(m).toEqual({ kind: 'cc', channel: 9, data1: 20, data2: 64 })
  })
})
