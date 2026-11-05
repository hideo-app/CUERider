/** audio bus: the cue list ("Queue", e.g. ch5 MUSIC) or the instant cart ("Instant", e.g. ch6) */
export type BusId = 'queue' | 'cart'

export interface BusSettings {
  deviceId: string
  volume: number
}

/** what happens to queue media already playing when a new one is started with GO / hotkey */
export type TransitionMode = 'overlap' | 'fadeout' | 'crossfade' | 'cut'

/** where a video cue is shown */
export type VideoTarget = 'window' | 'obs'

export type CueType = 'audio' | 'video' | 'fade' | 'stop' | 'wait' | 'memo'

/** none = stop here · auto-continue = fire next cue right after this one starts · auto-follow = fire next when this one ends */
export type ContinueMode = 'none' | 'auto-continue' | 'auto-follow'

export interface CueBase {
  id: string
  number: string
  name: string
  type: CueType
  color: string
  /** seconds to wait before the action starts */
  preWait: number
  continueMode: ContinueMode
  /** single-key or combo hotkey (e.g. "1", "Shift+A") that fires this cue directly */
  hotkey: string
  notes: string
  /** if true, cue is skipped by GO and chains */
  disabled: boolean
}

export interface MediaCueFields {
  /** absolute path (desktop) or blob:/http URL (browser) */
  file: string
  fileName: string
  /** gain in dB, 0 = unity */
  volume: number
  /** seconds, trim in */
  startAt: number
  /** seconds, trim out (0 = end of file) */
  endAt: number
  fadeIn: number
  fadeOut: number
  loop: boolean
  /** detected file duration in seconds */
  fileDuration: number
  /** -1 left … 0 centre … 1 right */
  pan: number
  /** 'default' = use the show setting */
  transition: TransitionMode | 'default'
  /** seconds; 0 = use the show setting */
  transitionTime: number
}

export interface AudioCue extends CueBase, MediaCueFields {
  type: 'audio'
}

export type VideoFit = 'contain' | 'cover' | 'fill'

export interface VideoCue extends CueBase, MediaCueFields {
  type: 'video'
  fit: VideoFit
  /** keep last frame visible when the video ends */
  holdLastFrame: boolean
  target: VideoTarget
}

export interface FadeCue extends CueBase {
  type: 'fade'
  targetId: string
  duration: number
  /** target level in dB; -Infinity is represented by -60 or lower */
  targetVolume: number
  stopWhenDone: boolean
}

export interface StopCue extends CueBase {
  type: 'stop'
  /** '' = stop everything */
  targetId: string
  fadeTime: number
}

export interface WaitCue extends CueBase {
  type: 'wait'
  duration: number
}

export interface MemoCue extends CueBase {
  type: 'memo'
}

export type Cue = AudioCue | VideoCue | FadeCue | StopCue | WaitCue | MemoCue
export type MediaCue = AudioCue | VideoCue

export type CartMode = 'toggle' | 'restart' | 'overlap'

export interface CartSlot {
  id: string
  label: string
  color: string
  file: string
  fileName: string
  volume: number
  fadeIn: number
  fadeOut: number
  loop: boolean
  fileDuration: number
  hotkey: string
  mode: CartMode
}

export interface ShowSettings {
  buses: Record<BusId, BusSettings>
  transition: TransitionMode
  /** crossfade / fade-out duration in seconds */
  transitionTime: number
  /** remove cues from the list once they have played */
  autoRemovePlayed: boolean
  /** fade used by Stop All (seconds) */
  panicFade: number
  /** if true GO is ignored for this many ms after a press (double-GO protection) */
  goLockMs: number
  cartColumns: number
}

export interface Show {
  app: 'CueRider'
  version: 1
  name: string
  cues: Cue[]
  cart: CartSlot[]
  settings: ShowSettings
}

export function isMediaCue(c: Cue): c is MediaCue {
  return c.type === 'audio' || c.type === 'video'
}
