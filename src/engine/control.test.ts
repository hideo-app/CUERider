import { describe, expect, it } from 'vitest'
import { midiMatches, parseMidi } from './midi'
import { dueNow, nextFire, normTime } from './wallClock'
import { parseOscArgs } from './oscControl'
import { createCue, defaultMidi } from '../model/factory'

describe('MIDI', () => {
  it('parses messages and treats Note On velocity 0 as Note Off', () => {
    expect(parseMidi(new Uint8Array([0x91, 60, 100]))).toEqual({ kind: 'noteOn', channel: 2, data1: 60, data2: 100 })
    expect(parseMidi(new Uint8Array([0x90, 60, 0]))?.kind).toBe('noteOff')
    expect(parseMidi(new Uint8Array([0xb0, 7, 64]))).toEqual({ kind: 'cc', channel: 1, data1: 7, data2: 64 })
    expect(parseMidi(new Uint8Array([0xc3, 5]))).toEqual({ kind: 'pc', channel: 4, data1: 5, data2: 0 })
  })

  it('matches channel, number and value conditions', () => {
    const t = { ...defaultMidi(), enabled: true, kind: 'cc' as const, channel: 1, data1: 7, data2Op: 'gt' as const, data2: 63 }
    expect(midiMatches(t, { kind: 'cc', channel: 1, data1: 7, data2: 64 })).toBe(true)
    expect(midiMatches(t, { kind: 'cc', channel: 1, data1: 7, data2: 10 })).toBe(false)
    expect(midiMatches(t, { kind: 'cc', channel: 2, data1: 7, data2: 64 })).toBe(false)
    expect(midiMatches({ ...t, channel: 0, data1: -1, data2Op: 'any' }, { kind: 'cc', channel: 9, data1: 1, data2: 0 })).toBe(true)
    expect(midiMatches({ ...t, enabled: false }, { kind: 'cc', channel: 1, data1: 7, data2: 64 })).toBe(false)
  })
})

describe('wall clock', () => {
  const cue = (time: string, days: number[] = []) => {
    const c = createCue('audio', '1', () => 'x')
    c.triggers.wallClock = { enabled: true, time, days }
    return c
  }

  it('normalises times', () => {
    expect(normTime('9:5')).toBe('09:05:00')
    expect(normTime('12:00:00')).toBe('12:00:00')
  })

  it('fires at the exact second on the chosen days', () => {
    const wed = new Date(2026, 10, 4, 12, 0, 0) // Wednesday
    expect(dueNow(cue('12:00'), wed)).toBe(true)
    expect(dueNow(cue('12:00:01'), wed)).toBe(false)
    expect(dueNow(cue('12:00', [1, 2]), wed)).toBe(false)
    expect(dueNow(cue('12:00', [3]), wed)).toBe(true)
  })

  it('computes the next occurrence', () => {
    const from = new Date(2026, 10, 4, 12, 30, 0) // Wed 12:30
    expect(nextFire(cue('12:00'), from)?.getDate()).toBe(5)
    expect(nextFire(cue('13:00'), from)?.getHours()).toBe(13)
    expect(nextFire(cue('12:00', [1]), from)?.getDay()).toBe(1)
  })
})

describe('OSC args', () => {
  it('parses numbers and quoted strings', () => {
    expect(parseOscArgs('1 2.5 hello "two words" -3')).toEqual([1, 2.5, 'hello', 'two words', -3])
  })
})
