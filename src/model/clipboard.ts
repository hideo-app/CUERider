/**
 * Copy / paste of cues and "Paste cue properties" (QLab).
 * Pure functions: the store decides where pasted cues go and how they are numbered.
 */
import type { Cue, CueType } from '../types'
import { hasTarget } from '../types'
import { uid } from '../utils/format'
import * as tree from './tree'
import { normalizeCue, type MigrateNames } from './migrate'

const MARK = 'CueRider/cues'

/** selected cues in list order, without those already inside a selected group */
export function topLevelSelection(cues: Cue[], ids: string[]): Cue[] {
  const sel = new Set(ids)
  const out: Cue[] = []
  tree.walk(cues, (c) => {
    if (sel.has(c.id)) {
      out.push(c)
      return false // its children come along with it
    }
  })
  return out
}

/** text put on the system clipboard (lets cues travel between CueRider windows) */
export function serializeCues(cues: Cue[]): string {
  return JSON.stringify({ app: MARK, version: 2, cues })
}

/** cues from clipboard text, or null if the text is not CueRider cues */
export function parseCues(text: string, names: MigrateNames): Cue[] | null {
  if (!text || !text.includes(MARK)) return null
  try {
    const data = JSON.parse(text)
    if (data?.app !== MARK || !Array.isArray(data.cues)) return null
    return data.cues.filter((c: unknown) => c && typeof c === 'object').map((c: Record<string, unknown>) => normalizeCue(c, names))
  } catch {
    return null
  }
}

export interface PasteContext {
  /** a cue with this id exists in the show (for targets pointing outside the pasted cues) */
  cueExists: (id: string) => boolean
  numberTaken: (n: string) => boolean
  hotkeyTaken: (hk: string) => boolean
}

/**
 * Fresh copies ready to insert: new ids, targets between pasted cues follow the copies,
 * targets to cues missing from this show are cleared, numbers and hotkeys already in use
 * are cleared (the store numbers the cues left without one).
 */
export function preparePaste(source: Cue[], ctx: PasteContext): Cue[] {
  const copies = JSON.parse(JSON.stringify(source)) as Cue[]
  const idMap = new Map<string, string>()
  tree.walk(copies, (c) => {
    const id = uid()
    idMap.set(c.id, id)
    c.id = id
  })
  const remap = (id: string) => (id ? (idMap.get(id) ?? (ctx.cueExists(id) ? id : '')) : '')
  const numbers = new Set<string>()
  const hotkeys = new Set<string>()
  tree.walk(copies, (c) => {
    if (hasTarget(c)) c.targetId = remap(c.targetId)
    if (c.type === 'target') c.newTargetId = remap(c.newTargetId)
    if (c.number && (ctx.numberTaken(c.number) || numbers.has(c.number))) c.number = ''
    if (c.number) numbers.add(c.number)
    const hk = c.triggers.hotkey
    if (hk && (ctx.hotkeyTaken(hk) || hotkeys.has(hk))) c.triggers.hotkey = ''
    if (hk) hotkeys.add(hk)
    delete c.cartPos
  })
  return copies
}

// ---------- paste cue properties ----------

/** a set of properties pasted together; a field is copied only if both cues have it */
export interface PropertyGroup {
  key: string
  fields: string[]
  /** cue types it applies to (source and destination); none = every type */
  types?: CueType[]
}

const MEDIA: CueType[] = ['audio', 'video']

export const PROPERTY_GROUPS: PropertyGroup[] = [
  { key: 'timing', fields: ['preWait', 'postWait', 'continueMode'] },
  { key: 'appearance', fields: ['color', 'flagged'] },
  { key: 'notes', fields: ['notes'] },
  { key: 'arming', fields: ['armed', 'skipIfDisarmed'] },
  { key: 'behaviour', fields: ['triggers.secondTrigger', 'triggers.onRelease', 'triggers.duck'] },
  { key: 'midi', fields: ['triggers.midi', 'triggers.wallClock', 'triggers.timecode'] },
  { key: 'levels', fields: ['volume', 'trim', 'pan', 'matrix', 'outLevels'], types: MEDIA },
  { key: 'fades', fields: ['fadeIn', 'fadeOut', 'fadePicture'], types: [...MEDIA, 'text'] },
  { key: 'playback', fields: ['rate', 'preservePitch', 'playCount'], types: MEDIA },
  { key: 'trim', fields: ['startAt', 'endAt', 'slices', 'firstSlicePlayCount'], types: MEDIA },
  { key: 'output', fields: ['bus', 'transition', 'transitionTime'], types: MEDIA },
  { key: 'effects', fields: ['effects'], types: [...MEDIA, 'mic'] },
  { key: 'picture', fields: ['target', 'fit', 'opacity', 'holdLastFrame', 'geometry'], types: ['video', 'text'] },
  { key: 'textStyle', fields: ['style'], types: ['text'] },
  { key: 'duration', fields: ['duration'], types: ['wait', 'text', 'fade', 'midi', 'timecode', 'mic'] },
  { key: 'midiMessage', fields: ['outputId', 'kind', 'channel', 'data1', 'data2', 'hold'], types: ['midi'] },
  { key: 'fadeShape', fields: ['curve', 'intensity', 'relative', 'level', 'pan', 'rate', 'opacity', 'matrix', 'effects', 'geometry', 'stopWhenDone'], types: ['fade'] },
  { key: 'stopFade', fields: ['fadeTime'], types: ['stop'] },
  { key: 'groupMode', fields: ['mode', 'shuffle', 'loop', 'crossfade', 'crossfadeTime'], types: ['group'] },
]

type Obj = Record<string, unknown>
const OPTIONAL_FIELDS = ['effects', 'geometry']

function getPath(o: Obj, path: string): { ok: boolean; value: unknown } {
  let cur: unknown = o
  for (const k of path.split('.')) {
    if (!cur || typeof cur !== 'object' || !(k in (cur as Obj))) return { ok: false, value: undefined }
    cur = (cur as Obj)[k]
  }
  return { ok: true, value: cur }
}

function setPath(o: Obj, path: string, value: unknown) {
  const keys = path.split('.')
  let cur = o
  for (const k of keys.slice(0, -1)) cur = cur[k] as Obj
  cur[keys[keys.length - 1]] = value
}

/** a field exists on the cue with a value of the same kind (e.g. `pan` is a number on media, an object on fades) */
function compatible(src: Cue, dst: Cue, path: string): boolean {
  const a = getPath(src as unknown as Obj, path)
  const b = getPath(dst as unknown as Obj, path)
  // fields a cue may not have yet (an effect chain)
  if (a.ok && !b.ok && OPTIONAL_FIELDS.includes(path)) return true
  if (!a.ok || !b.ok) return false
  return typeof a.value === typeof b.value && Array.isArray(a.value) === Array.isArray(b.value)
}

/** groups the source cue has something for */
const appliesTo = (g: PropertyGroup, c: Cue) => !g.types || g.types.includes(c.type)

export function groupsOf(src: Cue): PropertyGroup[] {
  return PROPERTY_GROUPS.filter((g) => appliesTo(g, src) && g.fields.some((f) => getPath(src as unknown as Obj, f).ok))
}

/** copies the chosen groups from `src` onto `dst`; returns how many fields changed */
export function pasteProperties(src: Cue, dst: Cue, groupKeys: string[]): number {
  if (src.id === dst.id) return 0
  let n = 0
  for (const g of PROPERTY_GROUPS) {
    if (!groupKeys.includes(g.key) || !appliesTo(g, src) || !appliesTo(g, dst)) continue
    for (const f of g.fields) {
      if (!compatible(src, dst, f)) continue
      const v = getPath(src as unknown as Obj, f).value
      const copy = v && typeof v === 'object' ? JSON.parse(JSON.stringify(v)) : v
      if (JSON.stringify(getPath(dst as unknown as Obj, f).value) === JSON.stringify(copy)) continue
      setPath(dst as unknown as Obj, f, copy)
      n++
    }
  }
  return n
}
