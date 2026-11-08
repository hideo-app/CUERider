/**
 * Remote control from a phone or a tablet on the local network (desktop app only).
 *
 * Rust (src-tauri/src/remote.rs) serves the remote page and checks each page's access key;
 * here the key's role decides which of the page's messages go through (remoteRoles.ts), and
 * those run through the OSC dictionary (oscControl.ts), as if they came from Companion.
 * The pages get the show as `state` (when its lists change) and `live` (what is on air, a few
 * times a second).
 *
 * Settings are kept on this computer (localStorage), not in the show: a show file passed on
 * does not carry the keys that open this computer.
 */
import { reactive, ref, watch } from 'vue'
import { isTauri, tauriInvoke as invoke } from '../platform'
import { isGroupCue, type Cue } from '../types'
import type { useShowStore } from '../stores/show'
import type { useTransportStore } from '../stores/transport'
import { LIVE_PROPS, WORKSPACE_ID, type OscHandler } from './oscControl'
import { asRole, remoteAllows, type RemoteRole } from './remoteRoles'
import type { RemoteLive, RemoteListState, RemoteState } from '../remote/protocol'

type ShowStore = ReturnType<typeof useShowStore>
type TransportStore = ReturnType<typeof useTransportStore>

export const REMOTE_DEFAULT_PORT = 7700
const KEY = 'cuerider.remote'

export interface RemoteKey {
  id: string
  name: string
  role: RemoteRole
  /** 22 random characters (128 bits): what the page's link carries */
  token: string
}

export interface RemoteConfig {
  enabled: boolean
  port: number
  keys: RemoteKey[]
}

function load(): RemoteConfig {
  const d: RemoteConfig = { enabled: false, port: REMOTE_DEFAULT_PORT, keys: [] }
  try {
    const v = JSON.parse(localStorage.getItem(KEY) ?? 'null') as Partial<RemoteConfig> | null
    if (!v) return d
    return {
      enabled: !!v.enabled,
      port: Number.isInteger(v.port) && v.port! >= 1024 && v.port! <= 65535 ? v.port! : REMOTE_DEFAULT_PORT,
      keys: Array.isArray(v.keys)
        ? v.keys
            .filter((k) => k && typeof k.token === 'string' && k.token.length >= 16)
            .map((k) => ({ id: String(k.id), name: String(k.name ?? ''), role: asRole(k.role), token: k.token }))
        : [],
    }
  } catch {
    return d
  }
}

export const remoteConfig = reactive<RemoteConfig>(load())

watch(
  remoteConfig,
  (v) => {
    try {
      localStorage.setItem(KEY, JSON.stringify(v))
    } catch {
      /* storage unavailable */
    }
  },
  { deep: true },
)

/** 128 random bits, URL-safe */
export function newToken(): string {
  const b = crypto.getRandomValues(new Uint8Array(16))
  return btoa(String.fromCharCode(...b)).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '')
}

export function addRemoteKey(name: string, role: RemoteRole): RemoteKey {
  const k: RemoteKey = { id: crypto.randomUUID(), name, role, token: newToken() }
  remoteConfig.keys.push(k)
  return k
}

export function removeRemoteKey(id: string) {
  const i = remoteConfig.keys.findIndex((k) => k.id === id)
  if (i >= 0) remoteConfig.keys.splice(i, 1)
}

/** a new token for a key: the pages that had the old one are closed */
export function renewRemoteKey(id: string) {
  const k = remoteConfig.keys.find((x) => x.id === id)
  if (k) k.token = newToken()
}

/** the page's link; the key is in the fragment (#), which browsers do not send to the server */
export function remoteLink(host: string, port: number, token: string): string {
  return `http://${host}:${port}/#k=${token}`
}

export interface RemoteStatus {
  running: boolean
  port: number
  clients: { conn: string; name: string; role: string; addr: string }[]
}

export const remoteError = ref('')

export async function remoteStatus(): Promise<RemoteStatus | null> {
  if (!isTauri) return null
  try {
    return await invoke<RemoteStatus>('remote_status')
  } catch {
    return null
  }
}

export async function remoteAddresses(): Promise<string[]> {
  if (!isTauri) return []
  try {
    return await invoke<string[]>('remote_addresses')
  } catch {
    return []
  }
}

export async function remoteQr(text: string): Promise<string> {
  return invoke<string>('remote_qr', { text })
}

// ---------------------------------------------------------------- what the pages get

/** a list's cues in order, groups' children after them (one level deeper) */
function flatten(cues: Cue[], depth: number, out: RemoteListState['cues'], show: ShowStore, osc: OscHandler) {
  for (const c of cues) {
    out.push({
      id: c.id,
      number: c.number,
      name: c.name,
      type: c.type,
      color: c.color,
      depth,
      armed: show.isArmed(c),
      fader: osc.cueLevel(c) !== undefined,
      cartPos: c.cartPos ? { row: c.cartPos.r, col: c.cartPos.c } : undefined,
    })
    if (isGroupCue(c)) flatten(c.children, depth + 1, out, show, osc)
  }
}

export function buildState(show: ShowStore, osc: OscHandler): RemoteState {
  return {
    t: 'state',
    workspace: WORKSPACE_ID,
    name: show.show.name,
    lists: show.lists.map((l) => {
      const cues: RemoteListState['cues'] = []
      flatten(l.cues, 0, cues, show, osc)
      return { id: l.id, name: l.name, kind: l.kind, rows: l.rows, cols: l.cols, cues }
    }),
  }
}

export function buildLive(show: ShowStore, transport: TransportStore, osc: OscHandler): RemoteLive {
  return {
    t: 'live',
    mode: show.canEdit ? 'edit' : 'show',
    activeListId: show.activeList.id,
    playheads: Object.fromEntries(show.lists.map((l) => [l.id, l.playheadId])),
    paused: transport.allPaused,
    running: transport.running
      .filter((r) => !r.preview)
      .map((r) => {
        const c = show.cueById(r.cueId)
        return {
          iid: r.iid,
          cueId: r.cueId,
          top: r.parentIid === null,
          state: r.state,
          elapsed: Math.round(r.elapsed * 10) / 10,
          duration: Math.round(r.duration * 10) / 10,
          prewaitElapsed: Math.round(r.prewaitElapsed * 10) / 10,
          prewaitDuration: r.prewaitDuration,
          loop: r.loop,
          level: c ? osc.liveLevel(c, r.iid) : undefined,
        }
      }),
  }
}

// ---------------------------------------------------------------- lifecycle

export function startRemoteControl(show: ShowStore, transport: TransportStore, osc: OscHandler | null) {
  if (!isTauri || !osc) return
  const oscIn: OscHandler = osc
  // reactive: the lists watch below runs again when the first page joins
  const clients = reactive(new Map<string, RemoteRole>())
  /** `json`: the message already serialized (state and live are compared as text first) */
  const sendJson = (conn: string | null, json: string) => invoke('remote_send', { conn, json }).catch(() => {})

  watch(
    () => JSON.stringify(remoteConfig),
    async () => {
      try {
        await invoke('remote_configure', { enabled: remoteConfig.enabled, port: remoteConfig.port, keys: remoteConfig.keys })
        remoteError.value = ''
      } catch (e) {
        remoteError.value = String(e)
        transport.notify(`Remote: ${e}`)
      }
    },
    { immediate: true },
  )

  // the lists: sent again when they change, only while someone is connected
  let lastState = ''
  watch(
    () => (clients.size ? JSON.stringify(buildState(show, osc)) : ''),
    (s) => {
      if (s && s !== lastState) sendJson(null, s)
      lastState = s
    },
  )

  // what is on air: a few times a second while someone is connected, only when it changed
  let lastLive = ''
  setInterval(() => {
    if (!clients.size) return
    const s = JSON.stringify(buildLive(show, transport, osc))
    if (s === lastLive) return
    lastLive = s
    sendJson(null, s)
  }, 200)

  import('@tauri-apps/api/event').then(({ listen }) => {
    listen<{ conn: string; role: string; name: string }>('remote-joined', (ev) => {
      clients.set(ev.payload.conn, asRole(ev.payload.role))
      show.lastInfo = `Remote: ${ev.payload.name}`
      lastState = JSON.stringify(buildState(show, osc))
      sendJson(ev.payload.conn, lastState)
      sendJson(ev.payload.conn, JSON.stringify(buildLive(show, transport, osc)))
    })
    listen<string>('remote-left', (ev) => {
      clients.delete(ev.payload)
    })
    listen<{ conn: string; role: string; address: string; args: (string | number | boolean | null)[] }>('remote-in', (ev) => {
      const m = ev.payload
      if (!remoteAllows(m.role, m.address, m.args, LIVE_PROPS)) {
        invoke('osc_reply', { conn: m.conn, address: m.address, json: JSON.stringify({ workspace_id: WORKSPACE_ID, address: m.address, status: 'denied', data: null }) })
        return
      }
      osc.handle({ conn: m.conn, address: m.address, args: m.args }, true)
      // what changed reaches the page at once, not at the next tick
      lastLive = ''
    })
  }).then(adoptClients)

  /**
   * After a reload of this page the pages stay connected to Rust, but nobody here knows them:
   * take them back from Rust and send them everything again
   */
  async function adoptClients() {
    const st = await remoteStatus()
    if (!st?.clients.length) return
    for (const c of st.clients) clients.set(c.conn, asRole(c.role))
    lastState = JSON.stringify(buildState(show, oscIn))
    sendJson(null, lastState)
    lastLive = ''
  }
}
