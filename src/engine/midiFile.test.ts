import { describe, expect, it } from 'vitest'
import { parseMidiFile, silence, trackNotes } from './midiFile'
import { midiCueBytes, mscBytes, parseSysex } from './midi'

/** a format-1 file: tempo track (120 → 60 bpm at beat 1) + a note track with running status */
function smf(): Uint8Array {
  const vlq = (n: number) => {
    const out = [n & 0x7f]
    while ((n >>= 7)) out.unshift((n & 0x7f) | 0x80)
    return out
  }
  const track = (body: number[]) => [0x4d, 0x54, 0x72, 0x6b, 0, 0, (body.length >> 8) & 0xff, body.length & 0xff, ...body]
  const tpq = 480
  const tempo = [0, 0xff, 0x51, 3, 0x07, 0xa1, 0x20, ...vlq(480), 0xff, 0x51, 3, 0x0f, 0x42, 0x40, 0, 0xff, 0x2f, 0]
  // note on at 0, note on (running status) at beat 1, offs at beat 2, a SysEx
  const notes = [0, 0x90, 60, 100, ...vlq(480), 64, 100, ...vlq(480), 0x80, 60, 0, 0, 64, 0, 0, 0xf0, 3, 0x7d, 0x01, 0xf7, 0, 0xff, 0x2f, 0]
  return new Uint8Array([0x4d, 0x54, 0x68, 0x64, 0, 0, 0, 6, 0, 1, 0, 2, tpq >> 8, tpq & 0xff, ...track(tempo), ...track(notes)])
}

describe('MIDI files', () => {
  it('merge the tracks with the tempo map', () => {
    const f = parseMidiFile(smf())
    expect(f.events.map((e) => [e.time, e.bytes])).toEqual([
      [0, [0x90, 60, 100]],
      [0.5, [0x90, 64, 100]],
      // after beat 1 at 60 bpm: one second per beat
      [1.5, [0x80, 60, 0]],
      [1.5, [0x80, 64, 0]],
      [1.5, [0xf0, 0x7d, 0x01, 0xf7]],
    ])
    expect(f.duration).toBe(1.5)
    expect(() => parseMidiFile(new Uint8Array([1, 2, 3, 4]))).toThrow()
  })

  it('silence what is still held', () => {
    const held = new Set<number>()
    trackNotes(held, [0x91, 60, 100])
    trackNotes(held, [0x90, 62, 100])
    trackNotes(held, [0x90, 62, 0])
    const out = silence(held)
    expect(out[0]).toEqual([0x81, 60, 0])
    expect(out).toHaveLength(17)
  })
})

describe('MSC and SysEx', () => {
  it('builds MIDI Show Control messages', () => {
    expect(mscBytes({ device: 1, format: 0x10, command: 0x01, q: '12.5', list: '', path: '' })).toEqual([0xf0, 0x7f, 1, 2, 0x10, 1, 0x31, 0x32, 0x2e, 0x35, 0xf7])
    expect(mscBytes({ device: 127, format: 0x01, command: 0x02, q: '3', list: '1', path: '' })).toEqual([0xf0, 0x7f, 127, 2, 1, 2, 0x33, 0, 0x31, 0xf7])
    expect(mscBytes({ device: 127, format: 0x7f, command: 0x0a, q: '', list: '', path: '' })).toEqual([0xf0, 0x7f, 127, 2, 0x7f, 0x0a, 0xf7])
  })

  it('reads SysEx typed in hex', () => {
    expect(parseSysex('F0 7D 01 F7')).toEqual([0xf0, 0x7d, 1, 0xf7])
    expect(parseSysex('f0,0x7e,7f,f7')).toEqual([0xf0, 0x7e, 0x7f, 0xf7])
    expect(parseSysex('F0 80 F7')).toBeNull()
    expect(parseSysex('7D 01')).toBeNull()
    expect(midiCueBytes({ kind: 'sysex', channel: 1, data1: 0, data2: 0, sysex: 'F0 01 F7' })).toEqual([0xf0, 1, 0xf7])
    expect(midiCueBytes({ kind: 'file', channel: 1, data1: 0, data2: 0 })).toEqual([])
  })
})

import { mscForUs, parseMsc } from './midi'

describe('MSC in', () => {
  it('reads what mscBytes writes, and who it is for', () => {
    const m = parseMsc(mscBytes({ device: 3, format: 0x10, command: 0x01, q: '12.5', list: '2', path: '' }))
    expect(m).toEqual({ device: 3, format: 0x10, command: 1, q: '12.5', list: '2', path: '' })
    expect(parseMsc([0xf0, 0x7e, 1, 2, 3, 4, 0xf7])).toBeNull()
    expect(mscForUs(m!, 3)).toBe(true)
    expect(mscForUs(m!, 4)).toBe(false)
    expect(mscForUs({ ...m!, device: 127 }, 4)).toBe(true)
    expect(mscForUs(m!, 127)).toBe(true)
  })
})
