/**
 * Loads any saved show (v1 = flat list + jingle cart, v2 = workspace) into a valid v2 Show.
 * Every cue is filled with current defaults, so files from older builds keep working.
 */
import { busIds, CART_BUS, CUE_TYPES, FIXED_BUSES, isBusId, isGroupCue, QUEUE_BUS, type BusSettings, type ShowSettings, type WebOutput, type WindowOutput, type NdiOutput, type ObsOutput, FIRST_WEB_OUTPUT, WINDOW_TARGET, NDI_RATES, type Cue, type CueList, type CueType, type GroupCue, type SecondTrigger, type Show } from '../types'
import { createCue, createList, defaultBus, defaultSettings, type NameFn } from './factory'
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

  if (type === 'group') {
    const g = c as GroupCue
    g.children = (Array.isArray(raw.children) ? raw.children : []).filter(isObj).map((ch) => normalizeCue(ch, names))
  }
  if (!c.id) c.id = uid()
  return c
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
    const b = buses[id]
    if (b && !used.has(id) && !b.name.trim() && !b.deviceId && !b.nativeDevice && b.volume === 0) delete buses[id]
  }
  settings.buses = buses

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
  settings.videoTarget = fix(settings.videoTarget)
  const visit = (cues: Cue[]) => {
    for (const c of cues) {
      if ((c.type === 'video' || c.type === 'text') && 'target' in c) c.target = fix(c.target)
      if (isGroupCue(c)) visit(c.children)
    }
  }
  for (const l of lists) visit(l.cues)
}

export function migrateShow(data: unknown, names: MigrateNames): Show {
  if (!isObj(data) || data.app !== 'CueRider') throw new Error('not a CueRider show')
  const settingsRaw = isObj(data.settings) ? data.settings : {}
  const settings = fill(defaultSettings(), settingsRaw)
  // v1 had masterVolume / outputDeviceId before buses existed
  if (!isObj(settingsRaw.buses) && (settingsRaw.outputDeviceId !== undefined || settingsRaw.masterVolume !== undefined)) {
    settings.buses.queue = { ...settings.buses.queue, deviceId: String(settingsRaw.outputDeviceId ?? ''), volume: Number(settingsRaw.masterVolume ?? 0), name: '' }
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
  if (oldBuffer > 0)
    for (const r of [...busIds(settings).map((id) => settings.buses[id]), settings.audition])
      if (/^asio:/i.test(r.nativeDevice) && !settings.audioBuffers[r.nativeDevice]) settings.audioBuffers[r.nativeDevice] = oldBuffer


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
  const activeListId = lists.some((l) => l.id === data.activeListId) ? String(data.activeListId) : lists[0].id
  return { app: 'CueRider', version: 2, name: String(data.name ?? ''), lists, activeListId, settings }
}
