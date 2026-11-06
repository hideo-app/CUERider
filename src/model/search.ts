/** Find cues across every cue list and cart (Ctrl+F). */
import type { Cue, CueList } from '../types'
import { isMediaCue } from '../types'
import * as tree from './tree'

export interface SearchHit {
  cue: Cue
  list: CueList
  /** lower = better: exact number, number prefix, name start, name, other text */
  rank: number
  /** where it matched, for the result line (file name, notes…) when not the name */
  where: 'number' | 'name' | 'file' | 'notes' | 'text'
}

/** lower case, no accents: "Café" matches "cafe" */
export function fold(s: string): string {
  return s.normalize('NFD').replace(/[̀-ͯ]/g, '').toLowerCase()
}

function rankOf(c: Cue, q: string): Pick<SearchHit, 'rank' | 'where'> | null {
  const num = fold(c.number)
  if (num && num === q) return { rank: 0, where: 'number' }
  if (num && num.startsWith(q)) return { rank: 1, where: 'number' }
  const name = fold(c.name)
  if (name.startsWith(q)) return { rank: 2, where: 'name' }
  // every word of the query somewhere in the name ("news at" → "News at 12")
  const words = q.split(/\s+/).filter(Boolean)
  if (words.every((w) => name.includes(w))) return { rank: 3, where: 'name' }
  if (isMediaCue(c) && fold(c.fileName).includes(q)) return { rank: 4, where: 'file' }
  if (c.type === 'text' && fold(c.text).includes(q)) return { rank: 4, where: 'text' }
  if (fold(c.notes).includes(q)) return { rank: 5, where: 'notes' }
  return null
}

/** hits sorted by rank, then active list first, then list order */
export function searchCues(lists: CueList[], query: string, activeListId = '', limit = 50): SearchHit[] {
  const q = fold(query.trim())
  if (!q) return []
  const hits: (SearchHit & { order: number })[] = []
  let order = 0
  const sorted = [...lists].sort((a, b) => Number(b.id === activeListId) - Number(a.id === activeListId))
  for (const list of sorted)
    tree.walk(list.cues, (cue) => {
      const r = rankOf(cue, q)
      if (r) hits.push({ cue, list, ...r, order: order })
      order++
    })
  hits.sort((a, b) => a.rank - b.rank || a.order - b.order)
  return hits.slice(0, limit).map(({ order: _o, ...h }) => h)
}
