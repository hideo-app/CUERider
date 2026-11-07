// Effect presets: CueRider's own (factory), the show's (they travel with it) and the ones
// kept on this computer (localStorage). Built-in effects by kind, plugins by their id; a
// plugin preset carries its state.

import { reactive } from 'vue'
import { FACTORY_PRESETS, presetKey, type FxPreset } from '../model/effects'
import type { FxSlot } from '../types'

const KEY = 'cuerider.fxPresets'

export type PresetPlace = 'factory' | 'show' | 'local'
export type PresetMap = Record<string, FxPreset[]>

function load(): PresetMap {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? '{}')
    return v && typeof v === 'object' ? cleanPresets(v) : {}
  } catch {
    return {}
  }
}

const local = reactive<PresetMap>(load())

function saveLocal() {
  try {
    localStorage.setItem(KEY, JSON.stringify(local))
  } catch {
    /* not kept */
  }
}

/** presets as read from a file or a show: names, numbers, states only */
export function cleanPresets(raw: unknown): PresetMap {
  const out: PresetMap = {}
  if (!raw || typeof raw !== 'object') return out
  for (const [k, list] of Object.entries(raw as Record<string, unknown>)) {
    if (!Array.isArray(list)) continue
    const ok: FxPreset[] = []
    for (const p of list) {
      if (!p || typeof p !== 'object') continue
      const o = p as Record<string, unknown>
      if (typeof o.name !== 'string' || !o.name.trim()) continue
      const params: Record<string, number> = {}
      for (const [pk, v] of Object.entries((o.params as Record<string, unknown>) ?? {})) if (typeof v === 'number' && Number.isFinite(v)) params[pk] = v
      ok.push({ name: o.name.trim(), params, ...(typeof o.state === 'string' ? { state: o.state } : {}) })
    }
    if (ok.length) out[k] = ok
  }
  return out
}

/** the presets for a slot, with where each lives: CueRider's, the show's, this computer's */
export function presetsFor(s: FxSlot, show?: PresetMap): { p: FxPreset; where: PresetPlace }[] {
  const k = presetKey(s)
  return [
    ...(FACTORY_PRESETS[k] ?? []).map((p) => ({ p, where: 'factory' as const })),
    ...(show?.[k] ?? []).map((p) => ({ p, where: 'show' as const })),
    ...(local[k] ?? []).map((p) => ({ p, where: 'local' as const })),
  ]
}

function put(map: PresetMap, s: FxSlot, p: FxPreset) {
  const k = presetKey(s)
  map[k] = [...(map[k] ?? []).filter((x) => x.name !== p.name), p].sort((a, b) => a.name.localeCompare(b.name))
}

/** keeps the slot's current setting under `name` here, or in the show (`show` given) */
export function savePreset(s: FxSlot, name: string, show?: PresetMap) {
  const p: FxPreset = { name: name.trim(), params: { ...s.params }, ...(s.clap?.state ? { state: s.clap.state } : {}) }
  if (!p.name) return
  if (show) put(show, s, p)
  else {
    put(local, s, p)
    saveLocal()
  }
}

export function deletePreset(s: FxSlot, name: string, where: PresetPlace, show?: PresetMap) {
  const k = presetKey(s)
  if (where === 'show' && show) {
    show[k] = (show[k] ?? []).filter((x) => x.name !== name)
    if (!show[k].length) delete show[k]
  } else if (where === 'local') {
    local[k] = (local[k] ?? []).filter((x) => x.name !== name)
    if (!local[k].length) delete local[k]
    saveLocal()
  }
}

/** puts a preset on the slot (a plugin gets its state back) */
export function applyPreset(s: FxSlot, p: FxPreset) {
  s.params = { ...p.params }
  if (s.clap && p.state) s.clap.state = p.state
}

/** this computer's presets as a file */
export function exportPresets(): string {
  return JSON.stringify({ app: 'CueRider', kind: 'fx-presets', presets: local }, null, 1)
}

/** a presets file added to this computer's (same names replaced); how many came in */
export function importPresets(json: string): number {
  const v = JSON.parse(json) as Record<string, unknown>
  if (v?.app !== 'CueRider' || v.kind !== 'fx-presets') throw new Error('not a CueRider presets file')
  const add = cleanPresets(v.presets)
  let n = 0
  for (const [k, list] of Object.entries(add)) {
    for (const p of list) {
      local[k] = [...(local[k] ?? []).filter((x) => x.name !== p.name), p].sort((a, b) => a.name.localeCompare(b.name))
      n++
    }
  }
  saveLocal()
  return n
}
