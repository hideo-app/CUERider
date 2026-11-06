import { describe, expect, it } from 'vitest'
import type { AudioCue, Cue, CueList, GroupCue } from '../types'
import { createCue, createList } from './factory'
import { fold, searchCues } from './search'

const name = (type: string) => type

function make<T extends Cue>(type: Cue['type'], number: string, cueName: string, extra: Partial<T> = {}): T {
  const c = createCue(type, number, name) as T
  c.name = cueName
  return Object.assign(c, extra)
}

function list(id: string, cues: Cue[], kind: CueList['kind'] = 'list'): CueList {
  const l = createList(kind, id)
  l.id = id
  l.cues = cues
  return l
}

describe('search', () => {
  it('folds case and accents', () => {
    expect(fold('Café ÀB')).toBe('cafe ab')
  })

  it('puts an exact number first, then number prefix, then names', () => {
    const lists = [list('a', [make('audio', '10', 'Theme 1'), make('audio', '1', 'Bed'), make('audio', '2', 'Jingle 1')])]
    expect(searchCues(lists, '1').map((h) => h.cue.number)).toEqual(['1', '10', '2'])
  })

  it('matches every word of the query in the name, in any order', () => {
    const lists = [list('a', [make('audio', '1', 'News at 12'), make('audio', '2', 'Time signal')])]
    expect(searchCues(lists, '12 news').map((h) => h.cue.number)).toEqual(['1'])
  })

  it('finds file names, notes and text inside groups and carts', () => {
    const g = make<GroupCue>('group', '5', 'Block')
    g.children = [make<AudioCue>('audio', '6', 'Track', { fileName: 'weather_bed.wav' } as Partial<AudioCue>)]
    const lists = [list('a', [g]), list('c', [make('memo', '', 'Note', { notes: 'call the studio' })], 'cart')]
    const hits = searchCues(lists, 'weather')
    expect(hits.map((h) => [h.cue.number, h.where])).toEqual([['6', 'file']])
    expect(searchCues(lists, 'studio')[0].list.id).toBe('c')
  })

  it('prefers the active list among equal matches', () => {
    const lists = [list('a', [make('audio', '1', 'Jingle')]), list('b', [make('audio', '2', 'Jingle')])]
    expect(searchCues(lists, 'jingle', 'b').map((h) => h.list.id)).toEqual(['b', 'a'])
  })

  it('returns nothing for an empty query', () => {
    expect(searchCues([list('a', [make('audio', '1', 'x')])], '  ')).toEqual([])
  })
})
