// Effects in the desktop audio engine: chains of buses, inputs and cues, CLAP plugins (run
// in a plugin host process: see src-tauri/src/audio/fx/ext.rs).
//
// - `fxSet(owner, list)` hands a chain to the engine (values travel as parameters; a
//   changed list makes a new chain). Owners: "bus:<id>", "input:<id>", "cue:<id>"
// - the plugins' own windows report values and states back through "fx-event"; whoever
//   owns the chain (the transport store) writes them into the show (`onFxEvent`)

import { reactive } from 'vue'
import { isTauri, tauriInvoke } from '../platform'
import type { FxSlot } from '../types'

export interface ClapParamInfo {
  id: number
  name: string
  module: string
  min: number
  max: number
  default: number
  value: number
  flags: number
}

/** a plugin running for a slot (from its "ready") */
export interface ClapInfo {
  name: string
  latency: number
  hasGui: boolean
  params: ClapParamInfo[]
}

/** a plugin found on this computer */
export interface ClapPlugin {
  path: string
  id: string
  name: string
  vendor: string
  version: string
  description: string
  features: string[]
  /** 'vst3' for a VST3 module; missing = CLAP */
  format?: 'clap' | 'vst3'
}

export interface FxEvent {
  owner: string
  slot: string
  kind: 'ready' | 'param' | 'state' | 'closed' | 'opened' | 'error' | 'crashed' | string
  data: Record<string, unknown> | null
}

/** CLAP param flag: stepped (integers) */
export const CLAP_PARAM_IS_STEPPED = 1
/** CLAP param flags: hidden, read-only (clap/ext/params.h) */
const CLAP_PARAM_HIDDEN = 1 << 2
const CLAP_PARAM_READONLY = 1 << 3

export function visibleParams(info: ClapInfo | undefined): ClapParamInfo[] {
  return (info?.params ?? []).filter((p) => !(p.flags & (CLAP_PARAM_HIDDEN | CLAP_PARAM_READONLY)))
}

const PATHS_KEY = 'cuerider.clapPaths'

function storedPaths(): string[] {
  try {
    const v = JSON.parse(localStorage.getItem(PATHS_KEY) ?? '[]')
    return Array.isArray(v) ? v.filter((x) => typeof x === 'string') : []
  } catch {
    return []
  }
}

export const fx = reactive({
  /** the host executable is in this build */
  hostIncluded: false,
  plugins: [] as ClapPlugin[],
  /** files that failed to load (path → why) */
  scanErrors: [] as { path: string; error: string }[],
  scanning: false,
  scanned: false,
  /** folders searched besides CLAP's standard ones (this computer) */
  extraPaths: storedPaths(),
  /** owner → slot id → running plugin */
  info: {} as Record<string, Record<string, ClapInfo>>,
  /** owner → slot id → its window is open */
  open: {} as Record<string, Record<string, boolean>>,
})

let listening: Promise<void> | null = null
const handlers: ((e: FxEvent) => void)[] = []

/** receives what the plugins report (values moved in their windows, states, crashes) */
export function onFxEvent(h: (e: FxEvent) => void) {
  handlers.push(h)
  void listenFx()
}

function listenFx(): Promise<void> {
  if (!isTauri) return Promise.resolve()
  if (!listening) {
    listening = import('@tauri-apps/api/event').then(async ({ listen }) => {
      await listen<FxEvent>('fx-event', (e) => receive(e.payload))
      fx.hostIncluded = await tauriInvoke<boolean>('fx_host_included').catch(() => false)
    })
  }
  return listening
}

function receive(e: FxEvent) {
  const d = (e.data ?? {}) as Record<string, unknown>
  if (e.kind === 'ready') {
    ;(fx.info[e.owner] ??= {})[e.slot] = { name: String(d.name ?? ''), latency: Number(d.latency ?? 0), hasGui: d.hasGui === true, params: (d.params as ClapParamInfo[]) ?? [] }
  } else if (e.kind === 'param') {
    const p = fx.info[e.owner]?.[e.slot]?.params.find((x) => x.id === Number(d.id))
    if (p) p.value = Number(d.value)
  } else if (e.kind === 'opened' || e.kind === 'closed') {
    ;(fx.open[e.owner] ??= {})[e.slot] = e.kind === 'opened'
  } else if (e.kind === 'crashed') {
    delete fx.info[e.owner]
    delete fx.open[e.owner]
  }
  for (const h of handlers) h(e)
}

// ---------------------------------------------------------------- chains

const sent = new Map<string, string>()
const pendingSet = new Map<string, FxSlot[]>()
let flushTimer: ReturnType<typeof setTimeout> | null = null

/** `owner`'s chain is `list` (sent once it changed; a slider's moves are bunched) */
export function fxSet(owner: string, list: FxSlot[] | undefined) {
  if (!isTauri) return
  pendingSet.set(owner, list ?? [])
  if (flushTimer) return
  flushTimer = setTimeout(() => {
    flushTimer = null
    for (const [o, l] of pendingSet) {
      const json = JSON.stringify(l)
      if (sent.get(o) === json) continue
      sent.set(o, json)
      void tauriInvoke('audio_fx_set', { owner: o, effects: l }).catch((e) => console.warn('audio_fx_set', e))
    }
    pendingSet.clear()
  }, 30)
}

/** forget what was sent (the engine was set up again: everything goes again) */
export function fxResend() {
  sent.clear()
}

export interface FxMeter {
  /** gain reduction per slot (dB) since the last read */
  gr: number[]
  latencyMs: number
  /** made up for: a file is read ahead, heard on time */
  compensated: boolean
}

/** each owner's chain: gain reduction, latency (the newest voice of a cue) */
export function fxMeters(owners: string[]): Promise<Record<string, FxMeter>> {
  if (!isTauri || !owners.length) return Promise.resolve({})
  return tauriInvoke<Record<string, FxMeter>>('audio_fx_meters', { owners }).catch(() => ({}))
}

/** opens a plugin's window; `run` = the owner's whole chain (the run around the slot is used) */
export async function fxGui(owner: string, slotId: string, chain: FxSlot[]): Promise<void> {
  await listenFx()
  // the consecutive CLAP slots around this one: the run the engine would make
  const run = runAround(chain, slotId)
  if (!run.length) return
  await tauriInvoke('fx_gui', { owner, slot: slotId, run })
}

/** one of a plugin's own presets (CLAP preset discovery) */
export interface PluginPreset {
  name: string
  kind: number
  location: string | null
  loadKey: string | null
  factory: boolean
}

const pluginPresetCache = reactive<Record<string, PluginPreset[] | 'loading'>>({})

/** a plugin's own presets (asked once per plugin) */
export function pluginPresets(path: string, pluginId: string): PluginPreset[] {
  const k = `${path}|${pluginId}`
  const v = pluginPresetCache[k]
  if (v === undefined && isTauri) {
    pluginPresetCache[k] = 'loading'
    void tauriInvoke<PluginPreset[]>('fx_plugin_presets', { path, pluginId })
      .then((list) => (pluginPresetCache[k] = list ?? []))
      .catch(() => (pluginPresetCache[k] = []))
  }
  return Array.isArray(v) ? v : []
}

/** the run of CLAP slots around `slotId` (what the engine makes as one instance group) */
function runAround(chain: FxSlot[], slotId: string): FxSlot[] {
  const i = chain.findIndex((s) => s.id === slotId)
  if (i < 0) return []
  let a = i
  let b = i
  while (a > 0 && chain[a - 1].kind === 'clap') a--
  while (b + 1 < chain.length && chain[b + 1].kind === 'clap') b++
  return chain.slice(a, b + 1)
}

/** loads one of the plugin's own presets (its state comes back to the show) */
export async function fxLoadPluginPreset(owner: string, slotId: string, chain: FxSlot[], preset: PluginPreset): Promise<void> {
  await listenFx()
  await tauriInvoke('fx_load_preset', { owner, slot: slotId, run: runAround(chain, slotId), preset })
}

/** the plugins an editor started for `owner` are not needed now */
export function fxRelease(owner: string) {
  if (isTauri) void tauriInvoke('fx_release', { owner }).catch(() => {})
}

/** what `owner`'s running plugins are (after a reload the events were missed) */
export async function fxRefreshInfo(owner: string): Promise<void> {
  if (!isTauri) return
  await listenFx()
  const r = await tauriInvoke<Record<string, Record<string, unknown>>>('fx_info', { owner }).catch(() => ({}))
  for (const [slot, d] of Object.entries(r)) {
    ;(fx.info[owner] ??= {})[slot] = { name: String(d.name ?? ''), latency: Number(d.latency ?? 0), hasGui: d.hasGui === true, params: (d.params as ClapParamInfo[]) ?? [] }
  }
}

// ---------------------------------------------------------------- plugins on this computer

export async function scanPlugins(force = false): Promise<void> {
  if (!isTauri || fx.scanning) return
  await listenFx()
  fx.scanning = true
  try {
    const list = await tauriInvoke<Record<string, unknown>[]>('fx_scan', { extra: fx.extraPaths, force })
    fx.plugins = list
      .filter((p) => typeof p.id === 'string')
      .map((p) => ({
        path: String(p.path),
        id: String(p.id),
        name: String(p.name || p.id),
        vendor: String(p.vendor ?? ''),
        version: String(p.version ?? ''),
        description: String(p.description ?? ''),
        features: Array.isArray(p.features) ? (p.features as string[]) : [],
      }))
      // instruments are not effects
      .filter((p) => !p.features.includes('instrument') || p.features.includes('audio-effect'))
      .sort((a, b) => (a.vendor + a.name).localeCompare(b.vendor + b.name))
    fx.scanErrors = list.filter((p) => typeof p.error === 'string' && p.error && !p.id).map((p) => ({ path: String(p.path), error: String(p.error) }))
    fx.scanned = true
  } catch (e) {
    fx.scanErrors = [{ path: '', error: String((e as Error)?.message ?? e) }]
  } finally {
    fx.scanning = false
  }
}

export function setExtraPaths(paths: string[]) {
  fx.extraPaths = paths.filter((p) => p.trim())
  try {
    localStorage.setItem(PATHS_KEY, JSON.stringify(fx.extraPaths))
  } catch {
    /* not kept */
  }
}
