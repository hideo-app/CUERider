import { describe, expect, it } from 'vitest'
import type { AudioCue, Cue, FadeCue, GroupCue } from '../types'
import { createCue } from './factory'
import { groupsOf, parseCues, pasteProperties, preparePaste, serializeCues, topLevelSelection } from './clipboard'

const name = (type: string) => type
const names = { cueName: name, list: 'List', cart: 'Cart' }

function make<T extends Cue>(type: Cue['type'], id: string, number = id): T {
  const c = createCue(type, number, name) as T
  c.id = id
  return c
}

const ctx = (taken: string[] = [], existing: string[] = [], hotkeys: string[] = []) => ({
  cueExists: (id: string) => existing.includes(id),
  numberTaken: (n: string) => taken.includes(n),
  hotkeyTaken: (hk: string) => hotkeys.includes(hk),
})

describe('clipboard', () => {
  it('copies top-level selected cues in list order', () => {
    const g = make<GroupCue>('group', 'g')
    g.children = [make('audio', 'b'), make('audio', 'c')]
    const list = [make('audio', 'a'), g, make('audio', 'd')]
    expect(topLevelSelection(list, ['d', 'c', 'g', 'a']).map((c) => c.id)).toEqual(['a', 'g', 'd'])
    expect(topLevelSelection(list, ['c']).map((c) => c.id)).toEqual(['c'])
  })

  it('round-trips through clipboard text and ignores other text', () => {
    const a = make<AudioCue>('audio', 'a')
    a.volume = -6
    const back = parseCues(serializeCues([a]), names)!
    expect(back).toHaveLength(1)
    expect((back[0] as AudioCue).volume).toBe(-6)
    expect(parseCues('hello', names)).toBeNull()
    expect(parseCues('{"app":"CueRider/cues"', names)).toBeNull()
  })

  it('gives fresh ids and remaps targets inside the pasted cues', () => {
    const a = make<AudioCue>('audio', 'a', '1')
    const f = make<FadeCue>('fade', 'f', '2')
    f.targetId = 'a'
    const outside = make<FadeCue>('fade', 'o', '3')
    outside.targetId = 'elsewhere'
    const [a2, f2, o2] = preparePaste([a, f, outside], ctx())
    expect(a2.id).not.toBe('a')
    expect((f2 as FadeCue).targetId).toBe(a2.id)
    // target not in this show: cleared
    expect((o2 as FadeCue).targetId).toBe('')
    // source untouched
    expect(f.targetId).toBe('a')
  })

  it('keeps targets to cues that exist in this show', () => {
    const f = make<FadeCue>('fade', 'f')
    f.targetId = 'x'
    expect((preparePaste([f], ctx([], ['x']))[0] as FadeCue).targetId).toBe('x')
  })

  it('clears numbers and hotkeys already in use', () => {
    const a = make('audio', 'a', '1')
    a.triggers.hotkey = 'F1'
    const b = make('audio', 'b', '2')
    b.triggers.hotkey = 'F2'
    const [a2, b2] = preparePaste([a, b], ctx(['1'], [], ['F2']))
    expect(a2.number).toBe('')
    expect(b2.number).toBe('2')
    expect(a2.triggers.hotkey).toBe('F1')
    expect(b2.triggers.hotkey).toBe('')
  })

  it('pastes chosen property groups onto compatible cues only', () => {
    const src = make<AudioCue>('audio', 's')
    Object.assign(src, { volume: -10, trim: 2, pan: 0.5, fadeIn: 3, preWait: 1, color: '#f00' })
    const dst = make<AudioCue>('audio', 'd')
    const n = pasteProperties(src, dst, ['levels', 'appearance'])
    expect(n).toBe(4)
    expect([dst.volume, dst.trim, dst.pan, dst.color]).toEqual([-10, 2, 0.5, '#f00'])
    expect(dst.fadeIn).toBe(0)
    expect(dst.preWait).toBe(0)

    // a fade cue's pan is an object: not mixed up with the audio pan
    const fade = make<FadeCue>('fade', 'f')
    const before = JSON.stringify(fade.pan)
    pasteProperties(src, fade, ['levels', 'appearance'])
    expect(JSON.stringify(fade.pan)).toBe(before)
    expect(fade.color).toBe('#f00')
  })

  it('copies nested trigger settings without sharing objects', () => {
    const src = make('audio', 's')
    src.triggers.duck = { enabled: true, amount: 12, fadeTime: 1 }
    src.triggers.secondTrigger = 'hardStopRestart'
    const dst = make('memo', 'd')
    pasteProperties(src, dst, ['behaviour'])
    expect(dst.triggers.secondTrigger).toBe('hardStopRestart')
    expect(dst.triggers.duck).toEqual(src.triggers.duck)
    expect(dst.triggers.duck).not.toBe(src.triggers.duck)
  })

  it('lists only the groups a cue has', () => {
    const keys = groupsOf(make('memo', 'm')).map((g) => g.key)
    expect(keys).toContain('timing')
    expect(keys).not.toContain('levels')
    expect(groupsOf(make('audio', 'a')).map((g) => g.key)).toContain('levels')
    // a fade's pan / rate / opacity belong to its fade shape, not to the media groups
    const fadeKeys = groupsOf(make('fade', 'f')).map((g) => g.key)
    expect(fadeKeys).toContain('fadeShape')
    expect(fadeKeys).not.toContain('levels')
    expect(fadeKeys).not.toContain('picture')
  })
})
