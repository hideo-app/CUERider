// Effect presets saved on this computer (not in the show): built-in values, or a plugin's
// values and its state. Kept in localStorage by effect kind / plugin id.

import { reactive } from 'vue'
import { FACTORY_PRESETS, presetKey, type FxPreset } from '../model/effects'
import type { FxSlot } from '../types'

const KEY = 'cuerider.fxPresets'

function load(): Record<string, FxPreset[]> {
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? '{}')
    return v && typeof v === 'object' ? v : {}
  } catch {
    return {}
  }
}

const store = reactive<Record<string, FxPreset[]>>(load())

function save() {
  try {
    localStorage.setItem(KEY, JSON.stringify(store))
  } catch {
    /* not kept */
  }
}

/** the presets for a slot: CueRider's first, then the ones saved here */
export function presetsFor(s: FxSlot): FxPreset[] {
  return [...(FACTORY_PRESETS[presetKey(s)] ?? []), ...(store[presetKey(s)] ?? [])]
}

/** keeps the slot's current setting under `name` (replacing one with that name) */
export function savePreset(s: FxSlot, name: string) {
  const k = presetKey(s)
  const p: FxPreset = { name: name.trim(), params: { ...s.params }, ...(s.clap?.state ? { state: s.clap.state } : {}) }
  if (!p.name) return
  store[k] = [...(store[k] ?? []).filter((x) => x.name !== p.name), p].sort((a, b) => a.name.localeCompare(b.name))
  save()
}

export function deletePreset(s: FxSlot, name: string) {
  const k = presetKey(s)
  store[k] = (store[k] ?? []).filter((x) => x.name !== name)
  save()
}

/** puts a preset on the slot (a plugin gets its state back) */
export function applyPreset(s: FxSlot, p: FxPreset) {
  s.params = { ...p.params }
  if (s.clap && p.state) s.clap.state = p.state
}
