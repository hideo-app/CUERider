/**
 * Loads any saved show (v1 = flat list + jingle cart, v2 = workspace) into a valid v2 Show.
 * Every cue is filled with current defaults, so files from older builds keep working.
 */
import { CART_BUS, CUE_TYPES, FIXED_BUSES, isBusId, isGroupCue, MAX_OUTPUTS, QUEUE_BUS, type AudioInput, type AudioPatch, type BusSettings, type Crosspoints, type ShowSettings, type WebOutput, type WindowOutput, type NdiOutput, type ObsOutput, FIRST_WEB_OUTPUT, WINDOW_TARGET, NDI_RATES, type Cue, type CueList, type CueType, type GroupCue, type SecondTrigger, type Show, AUTO_TARGET, TRANSITION_MODES } from '../types'
import { createCue, createList, defaultBus, defaultPatch, defaultSettings, type NameFn } from './factory'
import { straightRoutes } from './matrix'
import { fixEffects } from './effects'
import { cleanGeometry } from './geometry'
import { cleanPresets } from '../engine/fxPresets'
import { uid } from '../utils/format'

type Raw = Record<string, unknown>

export interface MigrateNames {
  cueName: NameFn
  list: string
  cart: string
}

function isObj(v: unknown): v is Raw {
  return typeof v === 'object' && v !== null && !Array.isArray(v)
}

/** recursively fill missing keys of `target` from `defaults` (objects only, arrays kept as-is) */
function fill<T>(defaults: T, raw: unknown): T {
  if (!isObj(defaults) || !isObj(raw)) return (raw === undefined ? defaults : (raw as T))
  const out: Raw = { ...defaults }
  for (const [k, v] of Object.entries(raw)) {
    const d = (defaults as Raw)[k]
    // a default object is never replaced by a non-object (e.g. `triggers: null`)
    out[k] = isObj(d) ? (isObj(v) ? fill(d, v) : d) : v
  }
  return out as T
}

export function normalizeCue(raw: Raw, names: MigrateNames): Cue {
  const type = ((CUE_TYPES as readonly string[]).includes(raw.type as string) ? raw.type : 'memo') as CueType
  const base = createCue(type, String(raw.number ?? ''), names.cueName)
  const c = fill(base, raw) as Cue & Raw
  c.type = type
  // checked against the show's buses once they are known (see fixBuses)
  if ('bus' in c && (typeof c.bus !== 'string' || !c.bus)) c.bus = 'auto'

  // ---- v1 → v2 field renames ----
  if (typeof raw.hotkey === 'string' && !(isObj(raw.triggers) && raw.triggers.hotkey)) c.triggers.hotkey = raw.hotkey
  if (typeof raw.disabled === 'boolean' && raw.armed === undefined) {
    c.armed = !raw.disabled
    // v1 "disabled" meant "skipped by GO"
    c.skipIfDisarmed = raw.disabled
  }
  if ((type === 'audio' || type === 'video') && typeof raw.loop === 'boolean' && raw.playCount === undefined) {
    ;(c as Raw).playCount = raw.loop ? 0 : 1
  }
  if (type === 'fade' && typeof raw.targetVolume === 'number' && !isObj(raw.level)) {
    ;(c as Raw).level = { enabled: true, value: raw.targetVolume }
  }
  for (const k of ['hotkey', 'disabled', 'loop', 'targetVolume']) delete (c as Raw)[k]

  // crosspoints: only numbers / null, in rows
  if (type === 'audio' || type === 'video') {
    const m = c as Raw
    m.matrix = cleanMatrix(m.matrix)
    m.outLevels = cleanLevels(m.outLevels)
    m.fileChannels = Number.isInteger(m.fileChannels) && (m.fileChannels as number) > 0 ? m.fileChannels : 0
  }
  // picture geometry: cleaned, none (or all default) = no field
  if (type === 'video' || type === 'text') {
    const geo = cleanGeometry(raw.geometry)
    if (geo) (c as Raw).geometry = geo
    else delete (c as Raw).geometry
  }
  // effect chains: cleaned, none = no field
  if (type === 'audio' || type === 'video' || type === 'mic') {
    const fx = fixEffects((c as Raw).effects)
    if (fx?.length) (c as Raw).effects = fx
    else delete (c as Raw).effects
  }
  if (type === 'fade') {
    const f = (c as Raw).matrix as Raw
    f.enabled = f.enabled === true
    f.matrix = cleanMatrix(f.matrix)
    f.outLevels = cleanLevels(f.outLevels)
    // picture geometry: each part on / off with its value
    const g = isObj(raw.geometry) ? raw.geometry : {}
    const part = (k: string, d: number, lo: number, hi: number) => {
      const p = isObj(g[k]) ? g[k] : {}
      const v = typeof p.value === 'number' && Number.isFinite(p.value) ? Math.min(hi, Math.max(lo, p.value)) : d
      return { enabled: p.enabled === true, value: v }
    }
    const cp = isObj(g.crop) ? g.crop : {}
    const cv = isObj(cp.value) ? cp.value : {}
    const cn = (k: string) => (typeof cv[k] === 'number' && Number.isFinite(cv[k]) ? Math.min(100, Math.max(0, cv[k] as number)) : 0)
    ;(c as Raw).geometry = {
      x: part('x', 0, -400, 400),
      y: part('y', 0, -400, 400),
      scale: part('scale', 1, 0, 20),
      rotation: part('rotation', 0, -3600, 3600),
      crop: { enabled: cp.enabled === true, value: { l: cn('l'), r: cn('r'), t: cn('t'), b: cn('b') } },
    }
    const e = isObj(raw.effects) ? raw.effects : {}
    ;(c as Raw).effects = {
      enabled: e.enabled === true,
      targets: (Array.isArray(e.targets) ? e.targets : [])
        .filter(isObj)
        .filter((x) => typeof x.slot === 'string' && typeof x.param === 'string' && typeof x.value === 'number' && Number.isFinite(x.value))
        .map((x) => ({ ...(typeof x.owner === 'string' && /^(bus|input):/.test(x.owner) ? { owner: x.owner } : {}), slot: x.slot, param: x.param, value: x.value })),
    }
  }

  if (type === 'group') {
    const g = c as GroupCue
    g.children = (Array.isArray(raw.children) ? raw.children : []).filter(isObj).map((ch) => normalizeCue(ch, names))
  }
  if (!c.id) c.id = uid()
  return c
}

const dbOrNull = (v: unknown) => (typeof v === 'number' && Number.isFinite(v) ? v : null)

function cleanMatrix(v: unknown): Crosspoints {
  if (!Array.isArray(v)) return []
  return v.slice(0, MAX_OUTPUTS).map((row) => (Array.isArray(row) ? row.slice(0, MAX_OUTPUTS).map(dbOrNull) : []))
}

function cleanLevels(v: unknown): number[] {
  return Array.isArray(v) ? v.slice(0, MAX_OUTPUTS).map((x) => dbOrNull(x) ?? 0) : []
}

const CART_MODE: Record<string, SecondTrigger> = { toggle: 'panic', restart: 'hardStopRestart', overlap: 'newInstance' }

/** v1 jingle slots → audio cues in a cart list */
function cartFromV1(slots: Raw[], cols: number, names: MigrateNames): CueList {
  const cart = createList('cart', names.cart)
  cart.cols = Math.max(1, Math.min(15, cols || 4))
  cart.rows = Math.max(1, Math.min(15, Math.ceil(slots.length / cart.cols) || 4))
  slots.forEach((s, i) => {
    if (!s.file) return
    const cue = normalizeCue(
      {
        type: 'audio',
        name: s.label || s.fileName,
        file: s.file,
        fileName: s.fileName,
        volume: s.volume,
        fadeIn: s.fadeIn,
        fileDuration: s.fileDuration,
        color: s.color,
        playCount: s.loop ? 0 : 1,
      },
      names,
    )
    cue.triggers.hotkey = String(s.hotkey ?? '')
    cue.triggers.secondTrigger = CART_MODE[String(s.mode)] ?? 'panic'
    cue.cartPos = { r: Math.floor(i / cart.cols), c: i % cart.cols }
    cart.cues.push(cue)
  })
  return cart
}

/** the bus settings a file had before every bus was optional ('bus2'…'bus4' always existed) */
const LEGACY_OPTIONAL_BUSES = ['bus2', 'bus3', 'bus4']

/**
 * Buses: every saved bus gets the current defaults; the always-present 'queue' and 'cart'
 * are added if missing; the old fixed 'bus2'…'bus4' are dropped when nothing uses them and
 * they were never set up. Lists, cues and the video default that point to a bus the show
 * no longer has fall back to their defaults.
 */
function fixBuses(settings: ShowSettings, raw: Raw, lists: CueList[]) {
  const saved = isObj(raw.buses) ? raw.buses : {}
  const buses: Record<string, BusSettings> = {}
  for (const [id, b] of Object.entries(saved)) if (id && isObj(b)) buses[id] = fill(defaultBus(), b)
  for (const b of Object.values(buses)) b.enabled = b.enabled !== false
  for (const id of FIXED_BUSES) buses[id] ??= settings.buses[id] ?? defaultBus()
  // the v1 single output (set above) wins over an empty queue entry
  if (!isObj(raw.buses) && settings.buses.queue) buses.queue = settings.buses.queue

  const used = new Set<string>([settings.videoBus])
  const visit = (cues: Cue[]) => {
    for (const c of cues) {
      if ('bus' in c && typeof c.bus === 'string') used.add(c.bus)
      if (isGroupCue(c)) visit(c.children)
    }
  }
  for (const l of lists) {
    used.add(l.bus)
    visit(l.cues)
  }
  for (const id of LEGACY_OPTIONAL_BUSES) {
    // in use but never saved (they existed implicitly): keep them
    if (!buses[id] && used.has(id)) buses[id] = defaultBus()
    const b = buses[id] as (BusSettings & Raw) | undefined
    if (b && !used.has(id) && !b.name.trim() && !b.deviceId && !b.nativeDevice && b.volume === 0) delete buses[id]
  }
  for (const b of Object.values(buses)) {
    const fx = fixEffects((b as unknown as Raw).effects)
    if (fx?.length) b.effects = fx
    else delete b.effects
  }
  settings.buses = buses
  const presets = cleanPresets(raw.fxPresets)
  if (Object.keys(presets).length) settings.fxPresets = presets
  else delete settings.fxPresets
  fixPatches(settings, raw)
  fixInputs(settings, raw, lists)

  const known = (v: unknown) => isBusId(v, settings)
  for (const l of lists) if (!known(l.bus)) l.bus = l.kind === 'cart' ? CART_BUS : QUEUE_BUS
  const fixCues = (cues: Cue[]) => {
    for (const c of cues) {
      if ('bus' in c && c.bus !== 'auto' && c.bus !== 'embed' && !known(c.bus)) c.bus = 'auto'
      if (isGroupCue(c)) fixCues(c.children)
    }
  }
  for (const l of lists) fixCues(l.cues)
  if (settings.videoBus !== 'auto' && settings.videoBus !== 'embed' && !known(settings.videoBus)) settings.videoBus = 'auto'
}

/**
 * Audio inputs: a list of { id, name, device, channels }; Mic cues on an input the show
 * does not have lose it (they warn, see validate)
 */
function fixInputs(settings: ShowSettings, raw: Raw, lists: CueList[]) {
  const ids = new Set<string>()
  const inputs: AudioInput[] = []
  if (Array.isArray(raw.inputs))
    for (const i of raw.inputs)
      if (isObj(i) && typeof i.id === 'string' && /^[\w-]+$/.test(i.id) && !ids.has(i.id)) {
        ids.add(i.id)
        const channels = Array.isArray(i.channels) ? i.channels.filter((c): c is number => Number.isInteger(c) && c >= 0 && c < 256).slice(0, MAX_OUTPUTS) : []
        inputs.push({
          id: i.id,
          name: typeof i.name === 'string' ? i.name : '',
          device: typeof i.device === 'string' ? i.device : '',
          channels: channels.length ? channels : [0],
          ...(i.enabled === false ? { enabled: false } : {}),
          ...(fixEffects(i.effects)?.length ? { effects: fixEffects(i.effects) } : {}),
        })
      }
  settings.inputs = inputs
  const visit = (cues: Cue[]) => {
    for (const c of cues) {
      if (c.type === 'mic') {
        if (!ids.has(c.input)) c.input = ''
        const m = c as unknown as Raw
        m.matrix = cleanMatrix(m.matrix)
        m.outLevels = cleanLevels(m.outLevels)
      }
      if (isGroupCue(c)) visit(c.children)
    }
  }
  for (const l of lists) visit(l.cues)
}

/** where buses played before audio patches existed (on the bus itself) */
const LEGACY_ROUTING = ['nativeDevice', 'deviceId', 'outStart', 'outMono']

function cleanPatch(p: Raw & { id: string }): AudioPatch {
  const int = (v: unknown, lo: number, hi: number, d: number) => (typeof v === 'number' && Number.isFinite(v) ? Math.min(hi, Math.max(lo, Math.round(v))) : d)
  const str = (v: unknown) => (typeof v === 'string' ? v : '')
  const outputs = int(p.outputs, 1, MAX_OUTPUTS, 2)
  const routes = Array.isArray(p.routes)
    ? p.routes
        .filter(isObj)
        .map((r) => ({ out: int(r.out, -1, 1e6, -1), ch: int(r.ch, -1, 1e6, -1), db: dbOrNull(r.db) ?? 0 }))
        .filter((r) => r.out >= 0 && r.out < outputs && r.ch >= 0 && r.ch < 1024)
    : straightRoutes(outputs)
  return { id: p.id, name: str(p.name), nativeDevice: str(p.nativeDevice), deviceId: str(p.deviceId), outputs, routes }
}

/**
 * Audio patches. Shows from before them kept the device and channels on each bus (and on
 * the preview output): each different routing becomes a patch (two outputs on a channel
 * pair, or one on a single channel) and the buses point to it. Buses and the preview
 * pointing to a patch the show does not have go to the first one.
 */
function fixPatches(settings: ShowSettings, raw: Raw) {
  const patches: AudioPatch[] = []
  const ids = new Set<string>()
  if (Array.isArray(raw.patches))
    for (const p of raw.patches)
      if (isObj(p) && typeof p.id === 'string' && /^[\w-]+$/.test(p.id) && !ids.has(p.id)) {
        ids.add(p.id)
        patches.push(cleanPatch(p as Raw & { id: string }))
      }
  const legacy = !Array.isArray(raw.patches)
  const byRouting = new Map<string, string>()
  const take = (r: Raw) => {
    if (legacy) {
      const nativeDevice = typeof r.nativeDevice === 'string' ? r.nativeDevice : ''
      const deviceId = typeof r.deviceId === 'string' ? r.deviceId : ''
      const start = typeof r.outStart === 'number' && r.outStart >= 0 ? Math.round(r.outStart) : 0
      const mono = r.outMono === true
      const key = JSON.stringify([nativeDevice, deviceId, start, mono])
      let id = byRouting.get(key)
      if (!id) {
        let n = patches.length + 1
        while (ids.has(`patch${n}`)) n++
        id = `patch${n}`
        ids.add(id)
        patches.push({ id, name: '', nativeDevice, deviceId, outputs: mono ? 1 : 2, routes: straightRoutes(mono ? 1 : 2, start) })
        byRouting.set(key, id)
      }
      r.patchId = id
    }
    for (const k of LEGACY_ROUTING) delete r[k]
  }
  for (const b of Object.values(settings.buses)) take(b as unknown as Raw)
  take(settings.audition as unknown as Raw)
  if (!patches.length) patches.push(defaultPatch())
  settings.patches = patches
  const known = (id: unknown) => patches.some((p) => p.id === id)
  for (const b of Object.values(settings.buses)) if (!known(b.patchId)) b.patchId = patches[0].id
  if (!known(settings.audition.patchId)) settings.audition.patchId = patches[0].id
}

/**
 * Web outputs: a list of { id, name } (older shows had one "OBS" output, id 'obs', which
 * stays the first). Video / text cues and the default target pointing to an output the
 * show does not have go to the first web output, or to the output window if there is none.
 */
function fixTargets(settings: ShowSettings, raw: Raw, lists: CueList[]) {
  // ids are unique across the three kinds of video bus
  const ids = new Set<string>()
  const goodId = (o: unknown): o is Raw & { id: string } => isObj(o) && typeof o.id === 'string' && /^[\w-]+$/.test(o.id) && !ids.has(o.id)
  const name = (o: Raw) => (typeof o.name === 'string' ? o.name : '')
  // off stays off; on is the default (not written)
  const off = (o: Raw) => (o.enabled === false ? { enabled: false } : {})

  // output windows: older shows had the one 'window'
  const wins: WindowOutput[] = []
  if (Array.isArray(raw.windowOutputs)) {
    for (const o of raw.windowOutputs)
      if (goodId(o)) {
        ids.add(o.id)
        wins.push({ id: o.id, name: name(o), ...off(o) })
      }
  } else {
    ids.add(WINDOW_TARGET)
    wins.push({ id: WINDOW_TARGET, name: '' })
  }
  const ndis: NdiOutput[] = []
  if (Array.isArray(raw.ndiOutputs))
    for (const o of raw.ndiOutputs)
      if (goodId(o)) {
        ids.add(o.id)
        const num = (v: unknown, lo: number, hi: number, d: number) => (typeof v === 'number' && v >= lo && v <= hi ? Math.round(v) : d)
        const fps = num(o.fps, 1, 120, 25)
        ndis.push({ id: o.id, name: name(o), width: num(o.width, 16, 7680, 1920), height: num(o.height, 16, 4320, 1080), fps: NDI_RATES.includes(fps) ? fps : 25, ...off(o) })
      }
  const obs: ObsOutput[] = []
  if (Array.isArray(raw.obsOutputs))
    for (const o of raw.obsOutputs)
      if (goodId(o)) {
        ids.add(o.id)
        const num = (v: unknown, lo: number, hi: number, d: number) => (typeof v === 'number' && v >= lo && v <= hi ? Math.round(v) : d)
        obs.push({ id: o.id, name: name(o), width: num(o.width, 16, 7680, 1920), height: num(o.height, 16, 4320, 1080), fps: num(o.fps, 1, 120, 30), ...off(o) })
      }
  const outs: WebOutput[] = []
  if (Array.isArray(raw.webOutputs)) {
    for (const o of raw.webOutputs)
      if (goodId(o)) {
        ids.add(o.id)
        outs.push({ id: o.id, name: name(o), ...off(o) })
      }
  } else if (!ids.has(FIRST_WEB_OUTPUT)) outs.push({ id: FIRST_WEB_OUTPUT, name: '' })
  settings.windowOutputs = wins
  settings.ndiOutputs = ndis
  settings.obsOutputs = obs
  settings.webOutputs = outs
  const all = [...wins, ...ndis, ...obs, ...outs]
  const fallback = outs[0]?.id ?? all[0]?.id ?? WINDOW_TARGET
  const fix = (t: unknown) => (all.some((o) => o.id === t) ? (t as string) : fallback)
  // a cue on "Automatic" keeps it (resolved when it plays)
  const fixCue = (t: unknown) => (t === AUTO_TARGET ? AUTO_TARGET : fix(t))
  settings.videoTarget = fix(settings.videoTarget)
  const visit = (cues: Cue[]) => {
    for (const c of cues) {
      if ((c.type === 'video' || c.type === 'text') && 'target' in c) c.target = fixCue(c.target)
      if (isGroupCue(c)) visit(c.children)
    }
  }
  for (const l of lists) {
    visit(l.cues)
    // a list's own default on an output that is gone: the show's default again
    if (l.videoTarget !== undefined && !all.some((o) => o.id === l.videoTarget)) delete l.videoTarget
  }
}

export function migrateShow(data: unknown, names: MigrateNames): Show {
  if (!isObj(data) || data.app !== 'CueRider') throw new Error('not a CueRider show')
  const settingsRaw = isObj(data.settings) ? data.settings : {}
  const settings = fill(defaultSettings(), settingsRaw)
  // v1 had masterVolume / outputDeviceId before buses existed
  if (!isObj(settingsRaw.buses) && (settingsRaw.outputDeviceId !== undefined || settingsRaw.masterVolume !== undefined)) {
    settings.buses.queue = { ...settings.buses.queue, deviceId: String(settingsRaw.outputDeviceId ?? ''), volume: Number(settingsRaw.masterVolume ?? 0), name: '' } as BusSettings
  }
  for (const k of ['masterVolume', 'outputDeviceId', 'cartColumns']) delete (settings as unknown as Raw)[k]
  // the desktop app always plays through the native engine now (the choice is gone)
  delete (settings as unknown as Raw).audioEngine
  // the output window's screen is picked from the Output menu now
  delete (settings as unknown as Raw).outputScreen
  // block size: per ASIO device (was one value for the whole engine)
  const oldBuffer = Number(settingsRaw.audioBuffer)
  delete (settings as unknown as Raw).audioBuffer
  if (!isObj(settings.audioBuffers)) settings.audioBuffers = {}
  for (const [k, v] of Object.entries(settings.audioBuffers)) if (!(Number.isFinite(v) && v > 0)) delete settings.audioBuffers[k]
  if (!isObj(settings.audioRates)) settings.audioRates = {}
  for (const [k, v] of Object.entries(settings.audioRates)) if (!(Number.isFinite(v) && v >= 8000)) delete settings.audioRates[k]


  let lists: CueList[]
  if (Array.isArray(data.lists)) {
    lists = data.lists.filter(isObj).map((l) => {
      const kind = l.kind === 'cart' ? 'cart' : 'list'
      const base = createList(kind, String(l.name ?? (kind === 'cart' ? names.cart : names.list)))
      return {
        ...base,
        ...l,
        kind,
        id: String(l.id ?? base.id),
        cues: (Array.isArray(l.cues) ? l.cues : []).filter(isObj).map((c) => normalizeCue(c, names)),
        rows: Number(l.rows ?? base.rows),
        cols: Number(l.cols ?? base.cols),
        playheadId: (l.playheadId as string | null) ?? null,
        bus: typeof l.bus === 'string' && l.bus ? l.bus : base.bus,
        ...(typeof l.videoTarget === 'string' && l.videoTarget ? { videoTarget: l.videoTarget } : {}),
        transition: TRANSITION_MODES.find((m) => m === l.transition),
      } as CueList
    })
  } else {
    // v1: one flat list + optional jingle cart
    const main = createList('list', names.list)
    main.cues = (Array.isArray(data.cues) ? data.cues : []).filter(isObj).map((c) => normalizeCue(c, names))
    main.playheadId = main.cues.find((c) => !(c.skipIfDisarmed && !c.armed))?.id ?? null
    lists = [main]
    const slots = (Array.isArray(data.cart) ? data.cart : []).filter(isObj)
    lists.push(slots.some((s) => s.file) ? cartFromV1(slots, Number(settingsRaw.cartColumns ?? 4), names) : createList('cart', names.cart))
  }
  if (!lists.length) lists.push(createList('list', names.list))
  fixBuses(settings, settingsRaw, lists)
  fixTargets(settings, settingsRaw, lists)
  if (oldBuffer > 0)
    for (const p of settings.patches)
      if (/^asio:/i.test(p.nativeDevice) && !settings.audioBuffers[p.nativeDevice]) settings.audioBuffers[p.nativeDevice] = oldBuffer

  const activeListId = lists.some((l) => l.id === data.activeListId) ? String(data.activeListId) : lists[0].id
  return { app: 'CueRider', version: 2, name: String(data.name ?? ''), lists, activeListId, settings }
}
