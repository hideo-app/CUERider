/**
 * Cue templates (QLab): a cue of each type whose settings new cues of that type start
 * from. What belongs to one cue only (its id, number, name, file, target, place, hotkey
 * and other triggers) is not part of a template.
 */
import type { Cue } from '../types'

type Obj = Record<string, unknown>

/** fields a template never carries */
const OWN = new Set([
  'id',
  'number',
  'name',
  'notes',
  'file',
  'fileName',
  'fileRel',
  'webSource',
  'fileDuration',
  'fileChannels',
  'loudness',
  'cartPos',
  'children',
  'collapsed',
  'targetId',
  'startAt',
  'endAt',
  'slices',
  'firstSlicePlayCount',
  'text',
])

/** what a cue gives as a template (a copy without its own fields; triggers: only how it reacts) */
export function makeTemplate(c: Cue): Partial<Cue> {
  const out: Obj = {}
  for (const [k, v] of Object.entries(c as unknown as Obj)) {
    if (OWN.has(k)) continue
    out[k] = v && typeof v === 'object' ? JSON.parse(JSON.stringify(v)) : v
  }
  const tr = c.triggers
  out.triggers = { secondTrigger: tr.secondTrigger, onRelease: tr.onRelease, duck: { ...tr.duck } }
  return out as Partial<Cue>
}

/** a new cue with its type's template on it (fields of the template the cue has, same kind) */
export function applyTemplate(c: Cue, tpl: Partial<Cue> | undefined): Cue {
  if (!tpl || tpl.type !== c.type) return c
  const dst = c as unknown as Obj
  for (const [k, v] of Object.entries(tpl as Obj)) {
    if (OWN.has(k) || k === 'type') continue
    if (k === 'triggers' && v && typeof v === 'object') {
      Object.assign(c.triggers, JSON.parse(JSON.stringify(v)))
      continue
    }
    const cur = dst[k]
    // a field the cue does not have of that kind (an older template) is left out; optional
    // ones (effects, geometry) are taken
    if (cur !== undefined && (typeof cur !== typeof v || Array.isArray(cur) !== Array.isArray(v))) continue
    dst[k] = v && typeof v === 'object' ? JSON.parse(JSON.stringify(v)) : v
  }
  return c
}

/** a passcode as stored in the show: SHA-256, hex (the show file never holds the passcode) */
export async function passcodeHash(code: string): Promise<string> {
  const bytes = new TextEncoder().encode(`cuerider:${code}`)
  const digest = await crypto.subtle.digest('SHA-256', bytes)
  return Array.from(new Uint8Array(digest), (b) => b.toString(16).padStart(2, '0')).join('')
}
