/**
 * Messages between CueRider and the remote page (JSON over the remote WebSocket).
 *
 * page → CueRider: `{t:'hello', key}` first, then `{t:'osc', address, args}` (the QLab
 * dictionary, as OSC) and `{t:'ping'}`.
 * CueRider → page: the ones below, plus `reply` (an answer to an OSC message) and `update`
 * (QLab update pushes, after `/updates 1`).
 */
import type { CueType, ListKind } from '../types'
import type { RunState } from '../engine/runtime/runtime'

export interface RemoteCue {
  id: string
  number: string
  name: string
  type: CueType
  color: string
  /** inside groups: how deep */
  depth: number
  armed: boolean
  /** has a main level a fader can ride */
  fader: boolean
  cartPos?: { row: number; col: number }
}

export interface RemoteListState {
  id: string
  name: string
  kind: ListKind
  rows: number
  cols: number
  cues: RemoteCue[]
}

/** the show's lists: on connect and whenever they change */
export interface RemoteState {
  t: 'state'
  workspace: string
  name: string
  lists: RemoteListState[]
}

export interface RemoteRunning {
  iid: string
  cueId: string
  /** not started by a group (the page lists these) */
  top: boolean
  state: RunState
  elapsed: number
  duration: number
  prewaitElapsed: number
  prewaitDuration: number
  loop: boolean
  /** main level in dB, when the cue has one */
  level?: number
}

/** what is on air: a few times a second, when it changed */
export interface RemoteLive {
  t: 'live'
  mode: 'show' | 'edit'
  /** the list GO plays (the operator's) */
  activeListId: string
  playheads: Record<string, string | null>
  paused: boolean
  running: RemoteRunning[]
}

export type ToRemote =
  | RemoteState
  | RemoteLive
  | { t: 'welcome'; role: string; name: string }
  | { t: 'denied' }
  /** the same key was used on another device, which took over */
  | { t: 'replaced' }
  | { t: 'pong' }
  | { t: 'reply'; address: string; reply: unknown }
  | { t: 'update'; address: string; args: unknown[] }
