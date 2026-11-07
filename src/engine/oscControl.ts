/**
 * QLab-compatible OSC dictionary (subset used by Bitfocus Companion and Stream Deck setups).
 * Rust receives the packets (UDP/TCP 53000) and forwards them here as `osc-in` events.
 */
import { watch } from 'vue'
import { isTauri, tauriInvoke as invoke } from '../platform'
import type { Cue, CueList } from '../types'
import { CART_BUS, QUEUE_BUS, isBusId, isGroupCue, patchOf } from '../types'
import type { useShowStore } from '../stores/show'
import type { useTransportStore } from '../stores/transport'
import { colorName, getCueProp, setCueProp, stepArgs, type Arg, type LiveChange, type PropContext } from './oscProps'

type ShowStore = ReturnType<typeof useShowStore>
type TransportStore = ReturnType<typeof useTransportStore>

interface OscIn {
  conn: string
  address: string
  args: (string | number | boolean | null)[]
}

export const WORKSPACE_ID = 'cuerider-workspace'
const VERSION = '5.0.0'

/** properties OSC may set in Show mode too: levels and picture, ridden while on air */
const LIVE_PROPS = new Set(['flagged', 'level', 'sliderLevel', 'pan', 'rate', 'opacity', 'translationX', 'translationY', 'scaleX', 'scaleY', 'rotation', 'rotationZ', 'rotateZ', 'layer'])

const alwaysReply = new Set<string>()
const authed = new Set<string>()

const QLAB_TYPES: Record<string, string> = { goto: 'GoTo', network: 'Network', devamp: 'Devamp' }

/** QLab cue type names */
function qlabType(c: Cue): string {
  return QLAB_TYPES[c.type] ?? c.type.charAt(0).toUpperCase() + c.type.slice(1)
}

export function startOscControl(show: ShowStore, transport: TransportStore) {
  if (!isTauri) return

  const cueJson = (c: Cue, list: CueList): Record<string, unknown> => ({
    uniqueID: c.id,
    number: c.number,
    name: c.name,
    listName: c.name,
    type: qlabType(c),
    colorName: colorName(c.color),
    flagged: c.flagged,
    armed: show.isArmed(c),
    cueListID: list.id,
    ...(isGroupCue(c) ? { cues: c.children.map((k) => cueJson(k, list)) } : {}),
  })

  const listsJson = () =>
    show.lists.map((l) => ({
      uniqueID: l.id,
      number: '',
      name: l.name,
      listName: l.name,
      type: l.kind === 'cart' ? 'Cart' : 'Cue List',
      colorName: 'none',
      flagged: false,
      armed: true,
      cues: l.cues.map((c) => cueJson(c, l)),
    }))

  function resolveCues(sel: string, byId: boolean): Cue[] {
    if (byId) return [show.cueById(sel)].filter((c): c is Cue => !!c)
    if (sel === 'selected') return show.selectedIds.map((id) => show.cueById(id)).filter((c): c is Cue => !!c)
    if (sel === 'playhead') return show.playheadCue ? [show.playheadCue] : []
    if (sel === 'active') return transport.running.map((r) => show.cueById(r.cueId)).filter((c): c is Cue => !!c)
    if (sel === '*') return show.allCues
    return show.allCues.filter((c) => c.number === sel)
  }

  function reply(m: OscIn, address: string, data: unknown, status = 'ok') {
    invoke('osc_reply', { conn: m.conn, address, json: JSON.stringify({ workspace_id: WORKSPACE_ID, address, status, data }) })
  }

  /** the outputs of the bus a cue plays on, and a Mic cue's input channels (its matrix) */
  function propContext(c: Cue): PropContext {
    const s = show.show.settings
    const list = show.listOfCue(c.id)
    const own = 'bus' in c && c.bus !== 'auto' && c.bus !== 'embed' && isBusId(c.bus, s) ? c.bus : null
    const bus = own ?? (list && isBusId(list.bus, s) ? list.bus : list?.kind === 'cart' ? CART_BUS : QUEUE_BUS)
    const input = c.type === 'mic' ? s.inputs.find((i) => i.id === c.input) : undefined
    return { outputs: patchOf(s, bus)?.outputs ?? 2, inputChannels: input?.channels.length ?? 1 }
  }

  /** a value set from outside reaches what the cue has on air at once (a very short fade) */
  function playLive(c: Cue, live: LiveChange) {
    if (live.geometry) transport.cueGeometryChanged(c)
    const { geometry: _g, ...values } = live
    if (!Object.keys(values).length || !transport.runtime.isRunning(c.id)) return
    transport.runtime.fadeCue(c.id, { duration: 0.05, curve: 'linear', intensity: 0.5, relative: false, stopWhenDone: false, ...values })
  }

  /**
   * reads (no value) or sets a property; what the cue has on air follows. In Show mode only
   * the values an operator rides live can be set (LIVE_PROPS): the rest of the list is locked
   */
  function cueProp(c: Cue, prop: string, args: Arg[]): unknown {
    const ctx = propContext(c)
    // live state and identity: read-only (arm / flag are not edits of the list)
    switch (prop) {
      case 'type':
        return qlabType(c)
      case 'uniqueID':
        return c.id
      case 'armed':
        if (args.length) show.armOverride[c.id] = !!args[0]
        return show.isArmed(c)
      case 'isRunning':
        return transport.runtime.isRunning(c.id)
      case 'isPaused':
        return transport.runtime.running(c.id).some((i) => i.state === 'paused')
      case 'isLoaded':
        return transport.isLoaded(c.id)
      case 'actionElapsed':
        return transport.runtime.running(c.id)[0]?.elapsed ?? 0
      case 'duration':
        if (!args.length) return transport.runtime.running(c.id)[0]?.duration ?? ('fileDuration' in c ? c.fileDuration : 'duration' in c ? c.duration : 0)
    }
    // level and sliderLevel take slot arguments when read
    const reading = prop === 'level' ? args.length === 0 || args.length === 2 : prop === 'sliderLevel' ? args.length <= 1 : args.length === 0
    if (reading) return getCueProp(c, prop, args, ctx)
    // Show mode: only what an operator rides on air (and the flag)
    if (!show.canEdit && !LIVE_PROPS.has(prop)) return undefined
    const live = setCueProp(c, prop, args, ctx)
    if (!live) return undefined
    playLive(c, live)
    return getCueProp(c, prop, prop === 'level' && args.length >= 3 ? args.slice(0, 2) : prop === 'sliderLevel' ? args.slice(0, 1) : [], ctx)
  }

  function cueAction(c: Cue, action: string): boolean {
    switch (action) {
      case 'start':
      case 'go':
        transport.triggerCue(c)
        return true
      case 'stop':
      case 'hardStop':
        transport.runtime.stopCue(c.id, 0)
        return true
      case 'panic':
        transport.runtime.stopCue(c.id, show.show.settings.panicFade)
        return true
      case 'pause':
        transport.runtime.pauseCue(c.id)
        return true
      case 'resume':
        transport.runtime.resumeCue(c.id)
        return true
      case 'togglePause':
        transport.runtime.togglePauseCue(c.id)
        return true
      case 'load':
        transport.runtime.load(c, 0)
        return true
      case 'preview':
        transport.preview(c)
        return true
      case 'reset':
        transport.runtime.resetCue(c)
        return true
      case 'devamp':
        transport.runtime.devampCue(c.id)
        return true
      case 'playhead': {
        const l = show.listOfCue(c.id)
        if (l) show.setPlayhead(c.id, l)
        return true
      }
    }
    return false
  }

  function handle(m: OscIn) {
    let addr = m.address
    // strip /workspace/{id}
    const ws = addr.match(/^\/workspace\/[^/]+(\/.*)$/)
    if (ws) addr = ws[1]
    const parts = addr.split('/').filter(Boolean)
    const arg = m.args[0] ?? undefined
    const needsAuth = !!show.show.settings.osc.passcode
    const ok = !needsAuth || authed.has(m.conn)
    const answer = (data: unknown) => reply(m, m.address, data)
    const ack = () => alwaysReply.has(m.conn) && answer(null)

    switch (parts[0]) {
      case 'version':
        return answer(VERSION)
      case 'workspaces':
        return answer([{ uniqueID: WORKSPACE_ID, displayName: show.show.name, hasPasscode: needsAuth, version: VERSION }])
      case 'connect':
        if (!needsAuth || String(arg ?? '') === show.show.settings.osc.passcode) {
          authed.add(m.conn)
          return reply(m, m.address, 'ok')
        }
        return reply(m, m.address, 'badpass', 'denied')
      case 'disconnect':
        authed.delete(m.conn)
        invoke('osc_subscribe', { conn: m.conn, on: false })
        return
      case 'alwaysReply':
        if (Number(arg) === 1) alwaysReply.add(m.conn)
        else alwaysReply.delete(m.conn)
        return
      case 'updates':
        invoke('osc_subscribe', { conn: m.conn, on: Number(arg ?? 1) === 1 })
        pushPlayhead()
        return
      case 'thump':
        return answer('thump')
    }
    if (!ok) return reply(m, m.address, null, 'denied')

    switch (parts[0]) {
      case 'go':
        transport.go()
        return ack()
      case 'stop':
      case 'hardStop':
        transport.runtime.panic(0)
        return ack()
      case 'panic':
        transport.panic()
        return ack()
      case 'panicInTime':
        transport.runtime.panic(Number(arg ?? show.show.settings.panicFade))
        return ack()
      case 'pause':
        transport.pauseAll()
        return ack()
      case 'resume':
        transport.resumeAll()
        return ack()
      case 'reset':
        transport.resetWorkspace()
        return ack()
      case 'playhead':
        if (parts[1] === 'next') show.movePlayhead(1)
        else if (parts[1] === 'previous') show.movePlayhead(-1)
        else if (parts[1]) {
          const c = resolveCues(parts[1], false)[0]
          if (c) cueAction(c, 'playhead')
        }
        return ack()
      case 'playheadId':
        if (arg) {
          const c = show.cueById(String(arg))
          if (c) cueAction(c, 'playhead')
          return ack()
        }
        return answer(show.playheadId ?? 'none')
      case 'select':
        if (parts[1] === 'next') show.moveSelection(1)
        else if (parts[1] === 'previous') show.moveSelection(-1)
        else if (parts[1]) {
          const c = resolveCues(parts[1], false)[0]
          if (c) show.select(c.id)
        }
        return ack()
      case 'selectedCues':
        return answer(resolveCues('selected', false).map((c) => cueJson(c, show.listOfCue(c.id)!)))
      case 'runningCues':
      case 'runningOrPausedCues':
        return answer(resolveCues('active', false).map((c) => cueJson(c, show.listOfCue(c.id)!)))
      case 'cueLists':
        return answer(listsJson())
      case 'cue':
      case 'cue_id': {
        const targets = resolveCues(decodeURIComponent(parts[1] ?? ''), parts[0] === 'cue_id')
        const what = parts[2] ?? 'start'
        if (!targets.length) return reply(m, m.address, null, 'error')
        if (cueAction(targets[0], what)) {
          targets.slice(1).forEach((c) => cueAction(c, what))
          return ack()
        }
        if (what === 'valuesForKeys') {
          let keys: string[] = []
          try {
            keys = JSON.parse(String(arg ?? '[]'))
          } catch {
            /* ignore */
          }
          return answer(Object.fromEntries(keys.map((k) => [k, cueProp(targets[0], k, [])])))
        }
        // QLab: a set goes to every cue the address names; the reply is the first one's value
        const step = parts[3] === '+' || parts[3] === '-' ? parts[3] : null
        let v: unknown
        for (const c of targets) {
          const args = step ? stepArgs(c, what, step, m.args, propContext(c)) : m.args
          const r = args ? cueProp(c, what, args) : undefined
          if (c === targets[0]) v = r
        }
        if (v === undefined) return reply(m, m.address, null, 'error')
        return answer(v)
      }
    }
    reply(m, m.address, null, 'error')
  }

  // ---- updates for subscribers (Companion feedback) ----
  function pushPlayhead() {
    for (const l of show.lists) {
      if (l.kind !== 'list') continue
      invoke('osc_broadcast', { address: `/update/workspace/${WORKSPACE_ID}/cueList/${l.id}/playbackPosition`, args: l.playheadId ? [l.playheadId] : [] })
    }
  }
  // only while the server is on: with OSC off nobody can be subscribed (osc_stop clears them)
  let stopUpdates: (() => void) | null = null
  function startUpdates() {
    if (stopUpdates) return
    const stops = [
      watch(() => show.lists.map((l) => l.playheadId).join(), pushPlayhead),
      watch(
        () => transport.running.map((r) => r.cueId + r.state).join(),
        (now, before) => {
          const ids = new Set([...(now ?? '').split(','), ...(before ?? '').split(',')].map((x) => x.replace(/(running|paused|prewait|stopping)$/, '')).filter(Boolean))
          for (const id of ids) invoke('osc_broadcast', { address: `/update/workspace/${WORKSPACE_ID}/cue_id/${id}`, args: [] })
          invoke('osc_broadcast', { address: `/update/workspace/${WORKSPACE_ID}/dashboard`, args: [] })
        },
      ),
      // cached allCues (depth-first, list by list) + each list's first cue id, which marks where it starts
      watch(
        () => JSON.stringify([show.lists.map((l) => l.cues[0]?.id ?? ''), show.allCues.map((c) => [c.id, c.number, c.name])]),
        () => invoke('osc_broadcast', { address: `/update/workspace/${WORKSPACE_ID}`, args: [] }),
      ),
    ]
    stopUpdates = () => {
      stops.forEach((s) => s())
      stopUpdates = null
    }
  }

  // ---- server lifecycle follows the show settings ----
  watch(
    () => [show.show.settings.osc.enabled, show.show.settings.osc.port] as const,
    async ([enabled, port]) => {
      if (enabled) startUpdates()
      else stopUpdates?.()
      try {
        if (enabled) await invoke('osc_start', { port })
        else await invoke('osc_stop')
      } catch (e) {
        transport.notify(`OSC: ${e}`)
      }
    },
    { immediate: true },
  )

  import('@tauri-apps/api/event').then(({ listen }) => listen<OscIn>('osc-in', (ev) => handle(ev.payload)))
}

/** for the Settings dialog */
export async function oscStatus(): Promise<{ running: boolean; port: number; tcp_clients: number; subscribers: number } | null> {
  if (!isTauri) return null
  try {
    return await invoke('osc_status')
  } catch {
    return null
  }
}

/** Network cue: OSC args "1 2.5 hello" → [1, 2.5, "hello"] */
export function parseOscArgs(s: string): (string | number)[] {
  const out: (string | number)[] = []
  const re = /"([^"]*)"|(\S+)/g
  let m: RegExpExecArray | null
  while ((m = re.exec(s))) {
    if (m[1] !== undefined) out.push(m[1])
    else out.push(/^-?\d+$/.test(m[2]) ? parseInt(m[2], 10) : /^-?\d*\.\d+$/.test(m[2]) ? parseFloat(m[2]) : m[2])
  }
  return out
}

export async function sendNetworkCue(c: Extract<Cue, { type: 'network' }>): Promise<void> {
  if (!isTauri) {
    if (c.protocol === 'http') {
      await fetch(c.url, { method: c.method, body: c.method === 'GET' ? undefined : c.body, mode: 'no-cors' })
      return
    }
    throw new Error('OSC requires the desktop app')
  }
  if (c.protocol === 'osc') await invoke('net_osc', { host: c.host, port: c.port, address: c.address, args: parseOscArgs(c.args) })
  else {
    const status = await invoke<number>('net_http', { method: c.method, url: c.url, body: c.body })
    if (status >= 400) throw new Error(`HTTP ${status}`)
  }
}
