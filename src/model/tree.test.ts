import { describe, expect, it } from 'vitest'
import type { Cue, GroupCue } from '../types'
import { flattenVisible, groupCues, locate, moveCues, playheadAfterGo, playheadStops, ungroup } from './tree'

function cue(id: string, extra: Partial<Cue> = {}): Cue {
  return {
    id,
    number: id,
    name: id,
    type: 'memo',
    color: '',
    notes: '',
    preWait: 0,
    postWait: 0,
    continueMode: 'none',
    armed: true,
    skipIfDisarmed: false,
    flagged: false,
    triggers: {} as Cue['triggers'],
    ...extra,
  } as Cue
}

function group(id: string, children: Cue[], mode: GroupCue['mode'] = 'timeline', extra: Partial<GroupCue> = {}): GroupCue {
  return { ...(cue(id) as object), type: 'group', mode, children, collapsed: false, shuffle: false, loop: false, crossfade: false, crossfadeTime: 2, ...extra } as GroupCue
}

const ids = (cs: Cue[]) => cs.map((c) => c.id)

describe('tree', () => {
  it('locates nested cues with depth', () => {
    const list = [cue('a'), group('g', [cue('b'), cue('c')])]
    const loc = locate(list, 'c')!
    expect(loc.depth).toBe(1)
    expect(loc.parent?.id).toBe('g')
    expect(loc.index).toBe(1)
  })

  it('hides children of collapsed groups', () => {
    const list = [group('g', [cue('b')], 'timeline', { collapsed: true }), cue('a')]
    expect(flattenVisible(list).map((r) => r.cue.id)).toEqual(['g', 'a'])
  })

  it('playhead only enters "start first and enter" groups', () => {
    const list = [group('t', [cue('t1')]), group('e', [cue('e1'), cue('e2')], 'startFirstEnter'), cue('z')]
    expect(ids(playheadStops(list))).toEqual(['t', 'e', 'e1', 'e2', 'z'])
  })

  it('playhead skips an auto-continue chain', () => {
    const list = [cue('a', { continueMode: 'auto-continue' }), cue('b', { continueMode: 'auto-follow' }), cue('c'), cue('d')]
    expect(playheadAfterGo(list, 'a')?.id).toBe('d')
    expect(playheadAfterGo(list, 'c')?.id).toBe('d')
    expect(playheadAfterGo(list, 'd')).toBeNull()
  })

  it('playhead jumps past a group', () => {
    const list = [group('g', [cue('g1'), cue('g2')]), cue('x')]
    expect(playheadAfterGo(list, 'g')?.id).toBe('x')
  })

  it('GO on a start-first-and-enter group moves to its second child, then out', () => {
    const list = [group('e', [cue('e1'), cue('e2')], 'startFirstEnter'), cue('x')]
    expect(playheadAfterGo(list, 'e')?.id).toBe('e2')
    expect(playheadAfterGo(list, 'e2')?.id).toBe('x')
  })

  it('skips disarmed cues marked skip-if-disarmed', () => {
    const list = [cue('a'), cue('b', { armed: false, skipIfDisarmed: true }), cue('c')]
    expect(playheadAfterGo(list, 'a')?.id).toBe('c')
    expect(ids(playheadStops(list))).toEqual(['a', 'c'])
  })

  it('groups and ungroups siblings', () => {
    const list = [cue('a'), cue('b'), cue('c')]
    expect(groupCues(list, ['c', 'b'], group('g', []))).toBe(true)
    expect(ids(list)).toEqual(['a', 'g'])
    expect(ids((list[1] as GroupCue).children)).toEqual(['b', 'c'])
    expect(ungroup(list, 'g')).toBe(true)
    expect(ids(list)).toEqual(['a', 'b', 'c'])
  })

  it('moves cues into a group and refuses moving a group into itself', () => {
    const list = [cue('a'), group('g', [cue('b')]), cue('c')]
    expect(moveCues(list, ['c', 'a'], 'g', 'inside')).toBe(true)
    expect(ids(list)).toEqual(['g'])
    expect(ids((list[0] as GroupCue).children)).toEqual(['b', 'a', 'c'])
    expect(moveCues(list, ['g'], 'b', 'after')).toBe(false)
  })
})
