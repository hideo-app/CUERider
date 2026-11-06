/**
 * Pure helpers for the cue tree (Group cues contain children).
 * No Vue / store imports so they can be unit-tested and reused by the runtime.
 */
import type { Cue, CueList, GroupCue } from '../types'
import { isGroupCue } from '../types'

export interface Located {
  cue: Cue
  parent: GroupCue | null
  siblings: Cue[]
  index: number
  depth: number
}

export interface FlatRow {
  cue: Cue
  depth: number
  parent: GroupCue | null
}

/** depth-first visit; return false from fn to skip a group's children */
export function walk(cues: Cue[], fn: (cue: Cue, parent: GroupCue | null, depth: number) => boolean | void, parent: GroupCue | null = null, depth = 0) {
  for (const c of cues) {
    const descend = fn(c, parent, depth)
    if (isGroupCue(c) && descend !== false) walk(c.children, fn, c, depth + 1)
  }
}

export function locate(cues: Cue[], id: string, parent: GroupCue | null = null, depth = 0): Located | null {
  for (let i = 0; i < cues.length; i++) {
    const c = cues[i]
    if (c.id === id) return { cue: c, parent, siblings: cues, index: i, depth }
    if (isGroupCue(c)) {
      const found = locate(c.children, id, c, depth + 1)
      if (found) return found
    }
  }
  return null
}

export function findCue(cues: Cue[], id: string): Cue | null {
  return locate(cues, id)?.cue ?? null
}

/** every cue in the tree, depth-first */
export function flattenAll(cues: Cue[]): FlatRow[] {
  const rows: FlatRow[] = []
  walk(cues, (cue, parent, depth) => {
    rows.push({ cue, depth, parent })
  })
  return rows
}

/** rows as shown in the list: children of collapsed groups are hidden */
export function flattenVisible(cues: Cue[]): FlatRow[] {
  const rows: FlatRow[] = []
  walk(cues, (cue, parent, depth) => {
    rows.push({ cue, depth, parent })
    return !(isGroupCue(cue) && cue.collapsed)
  })
  return rows
}

export function allCuesOf(lists: CueList[]): Cue[] {
  const out: Cue[] = []
  for (const l of lists) walk(l.cues, (c) => void out.push(c))
  return out
}

/** list that contains a cue (anywhere in its tree) */
export function listOf(lists: CueList[], id: string): CueList | null {
  return lists.find((l) => locate(l.cues, id)) ?? null
}

/** true if `id` is `ancestorId` or inside it */
export function isWithin(cues: Cue[], ancestorId: string, id: string): boolean {
  const anc = findCue(cues, ancestorId)
  if (!anc) return false
  if (anc.id === id) return true
  return isGroupCue(anc) && !!locate(anc.children, id)
}

/** remove a cue (with its children) from wherever it is; returns it */
export function removeCue(cues: Cue[], id: string): Cue | null {
  const loc = locate(cues, id)
  if (!loc) return null
  loc.siblings.splice(loc.index, 1)
  return loc.cue
}

/** a cue is skipped by sequences when it is disarmed and set to "skip if disarmed" */
export function isSkipped(c: Cue): boolean {
  return !c.armed && c.skipIfDisarmed
}

/** next sibling that takes part in sequences */
export function nextSibling(cues: Cue[], id: string): Cue | null {
  const loc = locate(cues, id)
  if (!loc) return null
  for (let i = loc.index + 1; i < loc.siblings.length; i++) if (!isSkipped(loc.siblings[i])) return loc.siblings[i]
  return null
}

/**
 * Cues the playhead can stand on, in order. Like QLab, the playhead does not enter
 * groups, except "Start first and enter" groups whose children are steps of the list.
 */
export function playheadStops(cues: Cue[]): Cue[] {
  const out: Cue[] = []
  walk(cues, (c) => {
    if (!isSkipped(c)) out.push(c)
    return isGroupCue(c) && c.mode === 'startFirstEnter'
  })
  return out
}

/**
 * Where the playhead goes after GO on `id`: past the cue's auto-continue / auto-follow
 * chain at its own level, then to the next playhead stop.
 */
export function playheadAfterGo(cues: Cue[], id: string): Cue | null {
  const loc = locate(cues, id)
  if (!loc) return null
  // walk the chain on the same level
  let last = loc.cue
  let i = loc.index
  while (last.continueMode !== 'none') {
    let j = i + 1
    while (j < loc.siblings.length && isSkipped(loc.siblings[j])) j++
    if (j >= loc.siblings.length) break
    i = j
    last = loc.siblings[j]
  }
  // a "start first and enter" group: GO starts its first child, playhead goes to the next child
  if (isGroupCue(loc.cue) && loc.cue.mode === 'startFirstEnter' && last === loc.cue) {
    const kids = loc.cue.children.filter((c) => !isSkipped(c))
    if (kids.length) {
      const after = playheadAfterGo(loc.cue.children, kids[0].id)
      if (after) return after
    }
  }
  const stops = playheadStops(cues)
  // first stop after `last` that is not inside it
  const flat = flattenAll(cues).map((r) => r.cue)
  const lastIdx = flat.indexOf(last)
  for (const s of stops) {
    const si = flat.indexOf(s)
    if (si > lastIdx && !(isGroupCue(last) && isWithin(cues, last.id, s.id))) return s
  }
  return null
}

/** wrap cues (siblings, contiguous or not) into a new group placed at the first one */
export function groupCues(cues: Cue[], ids: string[], group: GroupCue): boolean {
  const locs = ids.map((id) => locate(cues, id)).filter((l): l is Located => !!l)
  if (!locs.length) return false
  const parentSiblings = locs[0].siblings
  if (locs.some((l) => l.siblings !== parentSiblings)) return false
  locs.sort((a, b) => a.index - b.index)
  const at = locs[0].index
  for (const l of [...locs].reverse()) parentSiblings.splice(l.index, 1)
  group.children.push(...locs.map((l) => l.cue))
  parentSiblings.splice(at, 0, group)
  return true
}

/** replace a group by its children */
export function ungroup(cues: Cue[], id: string): boolean {
  const loc = locate(cues, id)
  if (!loc || !isGroupCue(loc.cue)) return false
  loc.siblings.splice(loc.index, 1, ...loc.cue.children)
  return true
}

/**
 * Move cues next to a reference row.
 * where: 'before' / 'after' the reference, or 'inside' (append to a group).
 */
export function moveCues(cues: Cue[], ids: string[], refId: string | null, where: 'before' | 'after' | 'inside'): boolean {
  // never move a group into itself
  if (refId && ids.some((id) => isWithin(cues, id, refId))) return false
  const moving: Cue[] = []
  // keep visual order
  const order = flattenAll(cues).map((r) => r.cue.id)
  for (const id of [...ids].sort((a, b) => order.indexOf(a) - order.indexOf(b))) {
    const c = removeCue(cues, id)
    if (c) moving.push(c)
  }
  if (!refId) {
    cues.push(...moving)
    return true
  }
  const ref = locate(cues, refId)
  if (!ref) {
    cues.push(...moving)
    return true
  }
  if (where === 'inside' && isGroupCue(ref.cue)) {
    ref.cue.children.push(...moving)
    ref.cue.collapsed = false
  } else ref.siblings.splice(where === 'after' ? ref.index + 1 : ref.index, 0, ...moving)
  return true
}
