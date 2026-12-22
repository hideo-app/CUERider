/**
 * What a remote page may do, by the role of its access key (Settings > Control > Remote).
 * Its messages speak the same QLab dictionary as OSC (oscControl.ts); this decides, before
 * they get there, which ones go through.
 *
 * - view:    reads only (cue lists, what is running, properties)
 * - operate: GO, stop, pause, playhead, single cues, and the values ridden on air
 *            (level, pan, rate, opacity, geometry…, see LIVE_PROPS)
 * - full:    everything an OSC client with the passcode can do, network triggers included
 */
export type RemoteRole = 'view' | 'operate' | 'full'
export const REMOTE_ROLES: RemoteRole[] = ['view', 'operate', 'full']

/** what a message does */
export type RemoteClass = 'session' | 'read' | 'operate' | 'full'

const SESSION = new Set(['version', 'workspaces', 'thump', 'updates', 'alwaysReply', 'connect', 'disconnect'])
const READS = new Set(['cueLists', 'selectedCues', 'runningCues', 'runningOrPausedCues'])
const TRANSPORT = new Set(['go', 'stop', 'hardStop', 'panic', 'panicInTime', 'pause', 'resume', 'reset', 'playhead', 'select'])
/** what /cue/{n}/… does to a cue, not a property */
const CUE_ACTIONS = new Set(['start', 'go', 'stop', 'hardStop', 'panic', 'pause', 'resume', 'togglePause', 'load', 'preview', 'reset', 'devamp', 'loop', 'playhead'])
/** properties that are only read, whatever the arguments */
const CUE_READS = new Set(['valuesForKeys', 'isRunning', 'isPaused', 'isLoaded', 'actionElapsed', 'type', 'uniqueID'])

export function classify(address: string, args: unknown[], liveProps: ReadonlySet<string>): RemoteClass {
  const addr = address.replace(/^\/workspace\/[^/]+(?=\/)/, '')
  const parts = addr.split('/').filter(Boolean)
  const head = parts[0] ?? ''
  if (SESSION.has(head)) return 'session'
  if (READS.has(head)) return 'read'
  if (head === 'playheadId') return args.length ? 'operate' : 'read'
  if (TRANSPORT.has(head)) return 'operate'
  if ((head === 'cue' || head === 'cue_id') && parts[1]) {
    const what = parts[2] ?? 'start'
    if (CUE_ACTIONS.has(what)) return 'operate'
    if (CUE_READS.has(what)) return 'read'
    const step = parts[3] === '+' || parts[3] === '-'
    // level / sliderLevel take slot arguments when read (oscControl's cueProp)
    const reading = !step && (what === 'level' ? args.length === 0 || args.length === 2 : what === 'sliderLevel' ? args.length <= 1 : args.length === 0)
    if (reading) return 'read'
    if (what === 'armed' || what === 'flagged' || liveProps.has(what)) return 'operate'
    return 'full'
  }
  // anything else: a network trigger's own address, or what this dictionary does not know
  return 'full'
}

const RANK: Record<RemoteClass, number> = { session: 0, read: 0, operate: 1, full: 2 }
const ROLE_RANK: Record<RemoteRole, number> = { view: 0, operate: 1, full: 2 }

export function asRole(r: string): RemoteRole {
  return (REMOTE_ROLES as string[]).includes(r) ? (r as RemoteRole) : 'view'
}

export function remoteAllows(role: string, address: string, args: unknown[], liveProps: ReadonlySet<string>): boolean {
  return RANK[classify(address, args, liveProps)] <= ROLE_RANK[asRole(role)]
}
