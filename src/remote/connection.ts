/**
 * The remote page's link to CueRider: the access key, the WebSocket, reconnection.
 *
 * The key comes in the link's fragment (`#k=…`, never sent to the server as part of a URL),
 * is kept on this device and taken out of the address bar. Without one the page asks for it.
 */
import { reactive } from 'vue'
import type { RemoteLive, RemoteState, ToRemote } from './protocol'
import { asRole, type RemoteRole } from '../engine/remoteRoles'

const KEY = 'cuerider.remote.key'

/** replaced: the same key was used on another device (one device per key): no retry */
export type LinkStatus = 'nokey' | 'connecting' | 'online' | 'offline' | 'denied' | 'replaced'

export const link = reactive({
  status: 'connecting' as LinkStatus,
  role: 'view' as RemoteRole,
  keyName: '',
  state: null as RemoteState | null,
  live: null as RemoteLive | null,
})

function storedKey(): string {
  try {
    return localStorage.getItem(KEY) ?? ''
  } catch {
    return ''
  }
}

function storeKey(k: string) {
  try {
    if (k) localStorage.setItem(KEY, k)
    else localStorage.removeItem(KEY)
  } catch {
    /* storage unavailable: the key lasts as long as the page */
  }
}

/** the key in the link wins over the stored one, and leaves the address bar */
function takeKeyFromUrl(): string {
  const m = location.hash.match(/[#&]k=([A-Za-z0-9_-]+)/)
  if (!m) return ''
  history.replaceState(null, '', location.pathname + location.search)
  return m[1]
}

let key = takeKeyFromUrl() || storedKey()
if (key) storeKey(key)

let ws: WebSocket | null = null
let retry = 0
let retryTimer: ReturnType<typeof setTimeout> | undefined
let pingTimer: ReturnType<typeof setInterval> | undefined
let lastPong = 0

export function send(address: string, args: (string | number | boolean)[] = []) {
  if (ws?.readyState === WebSocket.OPEN && link.status === 'online') ws.send(JSON.stringify({ t: 'osc', address, args }))
}

function scheduleRetry() {
  clearTimeout(retryTimer)
  // 0.5 s, 1 s, 2 s… up to 5 s
  const delay = Math.min(5000, 500 * 2 ** retry++)
  retryTimer = setTimeout(connect, delay)
}

export function connect() {
  clearTimeout(retryTimer)
  clearInterval(pingTimer)
  if (!key) {
    link.status = 'nokey'
    return
  }
  if (ws) {
    ws.onclose = null
    ws.close()
  }
  link.status = link.state ? 'offline' : 'connecting'
  const sock = new WebSocket(`${location.protocol === 'https:' ? 'wss' : 'ws'}://${location.host}/ws`)
  ws = sock
  /** closed on purpose: no retry */
  let final = false
  sock.onopen = () => sock.send(JSON.stringify({ t: 'hello', key }))
  sock.onmessage = (ev) => {
    let m: ToRemote
    try {
      m = JSON.parse(String(ev.data))
    } catch {
      return
    }
    switch (m.t) {
      case 'welcome':
        link.status = 'online'
        link.role = asRole(m.role)
        link.keyName = m.name
        retry = 0
        lastPong = Date.now()
        clearInterval(pingTimer)
        pingTimer = setInterval(() => {
          // no answer for a while: the network is gone, start again
          if (Date.now() - lastPong > 8000) connect()
          else sock.send(JSON.stringify({ t: 'ping' }))
        }, 3000)
        break
      case 'denied':
        final = true
        link.status = 'denied'
        break
      case 'replaced':
        final = true
        clearInterval(pingTimer)
        link.status = 'replaced'
        break
      case 'pong':
        lastPong = Date.now()
        break
      case 'state':
        link.state = m
        break
      case 'live':
        lastPong = Date.now()
        link.live = m
        break
    }
  }
  sock.onclose = () => {
    clearInterval(pingTimer)
    if (ws !== sock) return
    if (final) return
    link.status = 'offline'
    scheduleRetry()
  }
}

/** take the key back on this device (the other one is closed) */
export function reconnect() {
  retry = 0
  connect()
}

/** a key typed or pasted on the page (the whole link works too) */
export function useKey(text: string) {
  const m = text.trim().match(/(?:k=)?([A-Za-z0-9_-]{16,})\s*$/)
  if (!m) return false
  key = m[1]
  storeKey(key)
  retry = 0
  connect()
  return true
}

export function forgetKey() {
  key = ''
  storeKey('')
  if (ws) {
    ws.onclose = null
    ws.close()
    ws = null
  }
  link.state = null
  link.live = null
  link.status = 'nokey'
}

// back from the background (a phone's screen locked): reconnect at once
document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible' && key && (link.status === 'offline' || link.status === 'connecting')) {
    retry = 0
    connect()
  }
})
