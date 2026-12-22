/**
 * What is on air, kept across a page reload (F5, a dev reload): the native audio engine,
 * the output windows and the web outputs outlive the page, so the new page takes over
 * what they still play instead of stopping it (see transport `resume`).
 *
 * Kept in sessionStorage (it survives a reload of the same window, not a restart).
 */
import type { Geometry } from '../model/geometry'
import type { PlaylistState } from './runtime/runtime'
import type { VideoLiveState } from './videoBridge'

/** how an instance plays, i.e. how a new page gets it back */
export type LiveKind =
  /** in the native engine (tag = iid): attached */
  | 'native'
  /** Web Audio: gone with the page, started again where it was */
  | 'web'
  | 'video'
  | 'text'
  | 'timecode'
  /** a Group: its children come back by themselves */
  | 'group'
  /** wait / fade / held MIDI / silent media: a timer that goes on */
  | 'timer'
  /** still in its pre-wait */
  | 'prewait'

export interface SavedInstance {
  iid: string
  cueId: string
  parentIid: string | null
  kind: LiveKind
  preview: boolean
  paused: boolean
  /** seconds into the action (into the pre-wait for 'prewait') at `savedAt` */
  elapsed: number
  postWaitLeft: number | null
  playlist?: PlaylistState
  video?: VideoLiveState
  /** text: its opacity now */
  opacity?: number
  /** text: its geometry now */
  geometry?: Geometry
  /** on the as-run log, in that day's file */
  asrunDay?: string
  /** put in loop while on air (its cart pad held down) */
  heldLoop?: boolean
}

export interface SavedState {
  v: 1
  /** Date.now() when written */
  savedAt: number
  pausedAll: boolean
  armOverride: Record<string, boolean>
  targetOverride: Record<string, string>
  instances: SavedInstance[]
}

const KEY = 'cuerider.live'

export function writeLiveState(s: SavedState | null) {
  try {
    if (!s || !s.instances.length) sessionStorage.removeItem(KEY)
    else sessionStorage.setItem(KEY, JSON.stringify(s))
  } catch {
    /* storage full / unavailable: nothing to take over after a reload */
  }
}

export function readLiveState(): SavedState | null {
  try {
    const raw = sessionStorage.getItem(KEY)
    const s = raw ? (JSON.parse(raw) as SavedState) : null
    return s && s.v === 1 && Array.isArray(s.instances) ? s : null
  } catch {
    return null
  }
}

/** seconds into it now: a running one went on while the page reloaded */
export function elapsedNow(i: SavedInstance, savedAt: number, now: number): number {
  return i.paused ? i.elapsed : i.elapsed + Math.max(0, now - savedAt) / 1000
}

/** parents before their children (a child is adopted into a parent already there) */
export function parentsFirst(list: SavedInstance[]): SavedInstance[] {
  const byIid = new Map(list.map((i) => [i.iid, i]))
  const depth = (i: SavedInstance): number => {
    let d = 0
    for (let p = i.parentIid ? byIid.get(i.parentIid) : undefined; p && d < 64; p = p.parentIid ? byIid.get(p.parentIid) : undefined) d++
    return d
  }
  return [...list].sort((a, b) => depth(a) - depth(b))
}

/**
 * file seconds to start a Web Audio cue again from `elapsed` cue seconds: inside the pass
 * it was in (loops), at its rate
 */
export function restartOffset(elapsed: number, rate: number, passLen: number): number {
  const t = Math.max(0, elapsed) * (rate > 0 ? rate : 1)
  return passLen > 0 ? t % passLen : t
}
