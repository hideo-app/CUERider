import type { Crop, Geometry } from './model/geometry'
/**
 * CueRider workspace model (v2), modelled on QLab 5:
 * a workspace holds cue lists and carts; cues form a tree (Group cues have children).
 */

/**
 * audio buses, each with its own output: as many as the show needs (settings.buses, in
 * order). Two always exist: 'queue' "Queue" (default of cue lists) and 'cart' "Instant"
 * (default of carts); older shows also have 'bus2'…'bus4', the others get a generated id.
 */
export type BusId = string
export const QUEUE_BUS = 'queue'
export const CART_BUS = 'cart'
/** buses that cannot be removed */
export const FIXED_BUSES: readonly BusId[] = [QUEUE_BUS, CART_BUS]
/** the native engine holds 32 buses, one is the preview output */
export const MAX_BUSES = 24

/** the show's buses, in order */
export function busIds(settings: Pick<ShowSettings, 'buses'>): BusId[] {
  return Object.keys(settings.buses)
}

export function isBusId(v: unknown, settings: Pick<ShowSettings, 'buses'>): v is BusId {
  return typeof v === 'string' && Object.prototype.hasOwnProperty.call(settings.buses, v)
}

/**
 * the bus a cue plays on: its own (not 'auto' / 'embed', and one the show still has), else
 * its list's, else the default of the list's kind (carts: 'cart', cue lists: 'queue')
 */
export function resolveBus(own: unknown, list: Pick<CueList, 'bus' | 'kind'> | null | undefined, settings: Pick<ShowSettings, 'buses'>): BusId {
  if (own !== 'auto' && own !== 'embed' && isBusId(own, settings)) return own
  if (list && isBusId(list.bus, settings)) return list.bus
  return list?.kind === 'cart' ? CART_BUS : QUEUE_BUS
}

/** cue outputs of a patch, and file channels of a cue's matrix, at most */
export const MAX_OUTPUTS = 16

/** one crosspoint of a patch: cue output `out` → device channel `ch` (both 0-based), in dB */
export interface PatchRoute {
  out: number
  ch: number
  db: number
}

/**
 * Audio patch (QLab): a device and how the outputs of the cues sent to it reach its
 * channels. Buses play through a patch; several buses can share one.
 */
export interface AudioPatch {
  id: string
  /** '' = default name ("Patch 1", …) */
  name: string
  /** native engine device id; '' = system default */
  nativeDevice: string
  /** browser output device (Web Audio engine, and the sound of video cues) */
  deviceId: string
  /** outputs of the cues on it, 1…MAX_OUTPUTS */
  outputs: number
  /** crosspoints; a cue output with none is not heard */
  routes: PatchRoute[]
}

/** effects: built into the engine, or a CLAP plugin (run in the plugin host) */
export const FX_KINDS = ['eq', 'comp', 'limiter', 'gate', 'delay', 'clap'] as const
export type FxKind = (typeof FX_KINDS)[number]

/** a CLAP plugin in an effect slot */
export interface ClapRef {
  /** the .clap file */
  path: string
  pluginId: string
  name: string
  vendor?: string
  /** the plugin's own saved state (base64) */
  state?: string
}

/** one effect in a chain (desktop audio engine only) */
export interface FxSlot {
  id: string
  kind: FxKind
  bypass: boolean
  /** built-in: by key (dB, Hz, ms…); CLAP: by parameter id */
  params: Record<string, number>
  clap?: ClapRef
}

export interface BusSettings {
  /** the audio patch it plays through (an unknown one = the show's first) */
  patchId: string
  volume: number
  /** custom name; '' = default name ("Queue", "Instant", "Bus 2", …) */
  name: string
  /** off: its device is not opened and its cues run silent (settings kept) */
  enabled: boolean
  /** effects on the whole bus (after the cues are mixed, before its volume) */
  effects?: FxSlot[]
}

/** the patch of a bus or of the preview output ('audition'); the first one when not found */
export function patchOf(s: Pick<ShowSettings, 'buses' | 'patches' | 'audition'>, bus: string): AudioPatch | undefined {
  const id = bus === 'audition' ? s.audition.patchId : s.buses[bus]?.patchId
  return s.patches.find((p) => p.id === id) ?? s.patches[0]
}

/** an audio bus that plays (the preview output always does) */
export function busEnabled(s: Pick<ShowSettings, 'buses'>, id: string): boolean {
  return s.buses[id]?.enabled !== false
}


/** what happens to same-kind media already playing when a new one is started with GO / hotkey */
export type TransitionMode = 'overlap' | 'fadeout' | 'crossfade' | 'cut'
export const TRANSITION_MODES: TransitionMode[] = ['crossfade', 'fadeout', 'cut', 'overlap']

/** transition of the cues of a list set to "Default": a cart has its own, cue lists use the show's */
export function defaultTransition(list: Pick<CueList, 'kind' | 'transition'> | null | undefined, s: Pick<ShowSettings, 'transition'>): TransitionMode {
  return list?.kind === 'cart' ? (list.transition ?? 'overlap') : s.transition
}

/**
 * where a video / text cue is shown: a video bus, by id. Three kinds:
 * - output windows (drawn by the app: a window or full screen on a screen); the first is 'window'
 * - NDI sources (drawn by the app, sent on the network)
 * - web outputs (a page any browser can show: an OBS Browser Source, a second PC…)
 */
export type VideoTarget = string
export const WINDOW_TARGET = 'window'
/** a Video / Text cue's output "Automatic": its list's default video output, else the show's */
export const AUTO_TARGET = 'auto'
export type OutputKind = 'window' | 'ndi' | 'obs' | 'web'

export interface WindowOutput {
  id: string
  /** '' = default name ("Output window", "Window 2", …) */
  name: string
  /** false: off (no window; its cues run without picture), settings kept */
  enabled?: boolean
}

export interface NdiOutput {
  id: string
  /** '' = default name ("NDI 1", …); the network sees "PC (CueRider name)" */
  name: string
  width: number
  height: number
  /** 25, 30, 50, 60… (29 / 59 = 29.97 / 59.94) */
  fps: number
  /** false: off (no NDI source; its cues run without picture), settings kept */
  enabled?: boolean
}

/** a source of the CueRider OBS plugin: frames shared on the graphics card */
export interface ObsOutput {
  id: string
  /** '' = default name ("OBS 1", …) */
  name: string
  width: number
  height: number
  fps: number
  /** false: off (its cues run without picture), settings kept */
  enabled?: boolean
}

/** audio devices of the app itself: a bus can play into a web output's pages or an OBS source */
export const VIRTUAL_DEVICE = 'virtual:'
export function webAudioDevice(outputId: string): string {
  return `virtual:web:${outputId}`
}
export function obsAudioDevice(outputId: string): string {
  return `virtual:obs:${outputId}`
}
/** the CueRider CLAP plugin on a DAW track (REAPER…) playing this audio bus */
export function dawAudioDevice(busId: string): string {
  return `virtual:daw:${busId}`
}
/** slots a DAW track can send into CueRider with the CueRider Send plugin */
export const DAW_SLOTS = 16
/** the audio input a CueRider Send plugin in slot `n` (1…16) makes */
export function dawInputDevice(slot: number): string {
  return `virtual:daw-in:${slot}`
}

/** an audio input (a sound card's input channels, or a DAW track): Mic cues play it */
export interface AudioInput {
  id: string
  /** '' = default name ("Input 1", …) */
  name: string
  /** native engine device id ('' = the system's default input) or a DAW slot */
  device: string
  /** the device's channels it takes, 0-based ([0] = mono on input 1, [0, 1] = a stereo pair) */
  channels: number[]
  /** false: not opened (its Mic cues run silent), settings kept */
  enabled?: boolean
  /** effects every Mic cue of this input gets (before the cue's own) */
  effects?: FxSlot[]
}

export const NDI_SIZES: [number, number][] = [
  [1280, 720],
  [1920, 1080],
  [3840, 2160],
]
export const NDI_RATES = [24, 25, 29, 30, 50, 59, 60]
/** id of the first web output: older shows called it "OBS" and their cues point to it */
export const FIRST_WEB_OUTPUT = 'obs'

export interface WebOutput {
  id: string
  /** '' = default name ("Web output 1", …) */
  name: string
  /** false: off (its cues run without picture), settings kept */
  enabled?: boolean
}

type OutputLists = Pick<ShowSettings, 'windowOutputs' | 'ndiOutputs' | 'obsOutputs' | 'webOutputs'>

/** the kind of a video bus (null: no such bus in this show) */
export function outputKind(s: OutputLists, target: VideoTarget): OutputKind | null {
  if (s.windowOutputs.some((o) => o.id === target)) return 'window'
  if (s.ndiOutputs.some((o) => o.id === target)) return 'ndi'
  if (s.obsOutputs.some((o) => o.id === target)) return 'obs'
  if (s.webOutputs.some((o) => o.id === target)) return 'web'
  return null
}

/** the output a cue's `target` means: "Automatic" is its list's default (when that output still
 * exists), else the show's (settings.videoTarget) */
export function resolveVideoTarget(target: VideoTarget, list: Pick<CueList, 'videoTarget'> | null | undefined, s: OutputLists & Pick<ShowSettings, 'videoTarget'>): VideoTarget {
  if (target !== AUTO_TARGET) return target
  return list?.videoTarget && outputKind(s, list.videoTarget) ? list.videoTarget : s.videoTarget
}

/** a video bus that is on (an unknown one counts as off) */
export function outputEnabled(s: OutputLists, target: VideoTarget): boolean {
  const o = [...s.windowOutputs, ...s.ndiOutputs, ...s.obsOutputs, ...s.webOutputs].find((x) => x.id === target)
  return !!o && o.enabled !== false
}

/** a web output (its video sound may stay inside OBS) */
export function isWebTarget(target: VideoTarget, s: OutputLists): boolean {
  return outputKind(s, target) === 'web'
}

export const CUE_TYPES = [
  'audio',
  'video',
  'text',
  'group',
  'fade',
  'start',
  'stop',
  'pause',
  'load',
  'reset',
  'devamp',
  'goto',
  'target',
  'arm',
  'disarm',
  'wait',
  'memo',
  'network',
  'midi',
  'timecode',
  'mic',
] as const

export type CueType = (typeof CUE_TYPES)[number]

/** Ctrl+N makes a cue of these types (the same numbers as QLab where it has them) */
export const NEW_CUE_KEYS: Partial<Record<CueType, string>> = { group: '0', audio: '1', video: '3', text: '5', fade: '7', network: '8' }

/** none = stop here · auto-continue = fire next after post-wait · auto-follow = fire next when this one ends */
export type ContinueMode = 'none' | 'auto-continue' | 'auto-follow'

/** what a trigger does while the cue is already running (QLab "second trigger") */
export type SecondTrigger = 'nothing' | 'panic' | 'stop' | 'hardStop' | 'hardStopRestart' | 'devamp' | 'newInstance'
/** the second-trigger choices, in the order the inspector lists them */
export const SECOND_TRIGGERS: readonly SecondTrigger[] = ['nothing', 'panic', 'stop', 'hardStop', 'hardStopRestart', 'devamp', 'newInstance']

export type MidiKind = 'noteOn' | 'noteOff' | 'cc' | 'pc'
export type CompareOp = 'any' | 'eq' | 'gt' | 'lt'

export interface MidiTrigger {
  enabled: boolean
  kind: MidiKind
  /** 0 = any channel, 1–16 */
  channel: number
  /** note / controller / program number; -1 = any */
  data1: number
  data2Op: CompareOp
  data2: number
}

export interface WallClockTrigger {
  enabled: boolean
  /** "HH:MM:SS" (24h) */
  time: string
  /** 0 = Sunday … 6 = Saturday; empty = every day */
  days: number[]
}

export interface DuckSettings {
  enabled: boolean
  /** reduction in dB (positive number = how much the others go down) */
  amount: number
  fadeTime: number
}

/** fire when the incoming timecode runs over this time (see Settings → Timecode) */
export interface TimecodeTrigger {
  enabled: boolean
  /** "HH:MM:SS:FF" */
  time: string
}

/** a message from the network that starts the cue (QLab network trigger) */
export interface NetworkTrigger {
  enabled: boolean
  /** 'osc': an OSC address (and arguments); 'udp': a plain text datagram */
  kind: 'osc' | 'udp'
  /** OSC address, or the UDP text */
  address: string
  /** OSC arguments to match, as typed ("1 hello"); empty = any */
  args: string
}

export interface Triggers {
  hotkey: string
  /** releasing the hotkey counts as a second trigger (hold-to-play) */
  onRelease: boolean
  secondTrigger: SecondTrigger
  midi: MidiTrigger
  wallClock: WallClockTrigger
  timecode: TimecodeTrigger
  network: NetworkTrigger
  duck: DuckSettings
}

export interface CuePos {
  r: number
  c: number
}

export interface CueBase {
  id: string
  /** QLab-style: free text, unique in the workspace, may be empty */
  number: string
  name: string
  type: CueType
  color: string
  notes: string
  preWait: number
  /** only meaningful with auto-continue: next cue fires this long after the action starts */
  postWait: number
  continueMode: ContinueMode
  /** disarmed cues skip their action (sequences still continue) */
  armed: boolean
  /** disarmed + skip = removed from sequences entirely */
  skipIfDisarmed: boolean
  flagged: boolean
  triggers: Triggers
  /** position in a cart grid */
  cartPos?: CuePos
}

export interface Slice {
  /** seconds from the start of the file */
  time: number
  /** 0 = skip, -1 = infinite, n = play n times */
  playCount: number
}

/** a point of a level envelope: `t` seconds into the cue, `db` added there */
export interface EnvelopePoint {
  t: number
  db: number
}

/**
 * the web page a media file was downloaded from (YouTube, Instagram, TikTok… with yt-dlp):
 * the file lives in the download cache and comes back from here when it is missing
 */
export interface WebSource {
  /** the page's link */
  url: string
  /** yt-dlp extractor: Youtube, Instagram, TikTok… */
  site: string
  /** the content's id on that site */
  id: string
  title: string
  /** gone from the site after a while (stories): cannot be downloaded again */
  ephemeral?: boolean
  /** what the download asked of yt-dlp: a new download asks the same */
  opts?: WebOptions
}

/** options of a download from a link (yt-dlp) */
export interface WebOptions {
  /** only part of the media: from / to, seconds (to 0 = the end) */
  from?: number
  to?: number
  /** the part cut exactly at those times (re-encoded around the cuts: slower) */
  precise?: boolean
  /** highest picture height (0 = best); missing = this computer's setting */
  maxHeight?: number
  /** SponsorBlock (YouTube): sponsors, self-promotion and non-music parts cut out */
  sponsorBlock?: boolean
}

export interface MediaCueFields {
  /** absolute path (desktop) or blob:/http URL (browser) */
  file: string
  fileName: string
  /** gain in dB, 0 = unity */
  volume: number
  /** post-fader trim in dB (not affected by fades) */
  trim: number
  /** seconds, trim in */
  startAt: number
  /** seconds, trim out (0 = end of file) */
  endAt: number
  fadeIn: number
  fadeOut: number
  /** 1 = play once, n = n times, 0 = infinite loop */
  playCount: number
  /** slice markers inside [startAt, endAt]; the first slice starts at startAt */
  slices: Slice[]
  /** play count of the first slice (startAt → first marker) */
  firstSlicePlayCount: number
  /** playback rate 0.03…33 */
  rate: number
  preservePitch: boolean
  /**
   * `file` relative to the show's folder ("media/a.wav"), written on save: when the show
   * and its media move together (another PC, a USB stick) the media are found again
   */
  fileRel?: string
  /** downloaded from a web page (see WebSource) */
  webSource?: WebSource
  /**
   * integrated loudness (EBU R128) and sample peak of the trimmed part, measured by the
   * desktop app; `key` = file|startAt|endAt it was measured for (stale when they change)
   */
  loudness?: { lufs: number | null; peak: number | null; key: string }
  /** detected file duration in seconds */
  fileDuration: number
  /** channels of the file's sound (0 = not detected yet) */
  fileChannels: number
  /**
   * crosspoints, file channel (row) × cue output (column), dB; null = off. Empty = the
   * default matrix (see model/matrix)
   */
  matrix: Crosspoints
  /** level of each cue output in dB (missing = 0) */
  outLevels: number[]
  /** gang of each cue output's level ('' = none): same letter, they move together */
  outGangs?: string[]
  /**
   * level envelope: dB added at points of the cue's play time (seconds from its start, as
   * heard: loops count), straight lines between them, flat before the first and after the
   * last; empty / missing = none
   */
  envelope?: EnvelopePoint[]
  /** effects on the file's channels, before the fader */
  effects?: FxSlot[]
  /** -1 left … 0 centre … 1 right (cues with two outputs) */
  pan: number
  /**
   * 'auto' = the default bus of the cue's list (CueList.bus); for a video shown in
   * OBS, 'auto' = 'embed'. 'embed' (videos on OBS only) = the sound stays in the OBS
   * Browser Source, mixed by OBS.
   */
  bus: BusId | 'auto' | 'embed'
  /** 'default' = use the show setting (in a cart, the cart's) */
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
  /** 0…1 */
  opacity: number
  /** fade in / fade out / stop and transition fades also dissolve the picture, not only the sound */
  fadePicture: boolean
  /** position, scale, rotation, crop, layer on the output (none = full, as fitted) */
  geometry?: Geometry
}

export type TextPosition = 'lowerThird' | 'center' | 'top' | 'bottom'
export type TextAlign = 'left' | 'center' | 'right'

export interface TextStyle {
  font: string
  size: number
  bold: boolean
  italic: boolean
  color: string
  /** '' = no box */
  background: string
  align: TextAlign
  position: TextPosition
  /** percent offsets from the preset position */
  offsetX: number
  offsetY: number
}

export interface TextCue extends CueBase {
  type: 'text'
  text: string
  style: TextStyle
  /** 0 = until stopped */
  duration: number
  fadeIn: number
  fadeOut: number
  target: VideoTarget
  opacity: number
  /** position, scale, rotation, crop, layer on the output */
  geometry?: Geometry
}

export type GroupMode = 'timeline' | 'playlist' | 'startFirstEnter' | 'startFirst' | 'random'

export interface GroupCue extends CueBase {
  type: 'group'
  mode: GroupMode
  children: Cue[]
  collapsed: boolean
  /** playlist options */
  shuffle: boolean
  loop: boolean
  crossfade: boolean
  crossfadeTime: number
}

export type FadeCurve = 'scurve' | 'linear' | 'parametric'

export interface FadeParam<T = number> {
  enabled: boolean
  value: T
}

/** crosspoints, row × column, in dB; null = off */
export type Crosspoints = (number | null)[][]

/** what a Fade cue brings a cue's matrix to */
export interface MatrixFade {
  enabled: boolean
  matrix: Crosspoints
  outLevels: number[]
}

export interface FadeCue extends CueBase {
  type: 'fade'
  targetId: string
  duration: number
  curve: FadeCurve
  /** parametric curve shape 0…1 (0.5 ≈ equal power) */
  intensity: number
  /** relative: dB added to the current level / multiplicative opacity */
  relative: boolean
  level: FadeParam
  pan: FadeParam
  rate: FadeParam
  opacity: FadeParam
  /** crosspoints and output levels */
  matrix: MatrixFade
  /** parameters of the target's effects */
  effects: { enabled: boolean; targets: FxFadeTarget[] }
  /** the target's picture: position, scale, rotation, crop */
  geometry: GeoFadeParams
  stopWhenDone: boolean
}

/** the geometry a Fade cue moves, each part on or off */
export interface GeoFadeParams {
  x: FadeParam
  y: FadeParam
  scale: FadeParam
  rotation: FadeParam
  crop: FadeParam<Crop>
}

/** one effect parameter a Fade cue moves: the target's slot (id), its parameter (built-in
 * key or CLAP id) and the value it goes to */
export interface FxFadeTarget {
  /** whose chain: none = the target cue's; "bus:<id>", "input:<id>" */
  owner?: string
  slot: string
  param: string
  value: number
}

/** cues that act on another cue */
export interface TargetCueBase extends CueBase {
  /** '' = for stop: everything; otherwise required */
  targetId: string
}

export interface StopCue extends TargetCueBase {
  type: 'stop'
  fadeTime: number
}
export interface StartCue extends TargetCueBase {
  type: 'start'
}
export interface PauseCue extends TargetCueBase {
  type: 'pause'
}
export interface LoadCue extends TargetCueBase {
  type: 'load'
  /** seconds; negative = from the end */
  loadTime: number
}
export interface ResetCue extends TargetCueBase {
  type: 'reset'
}
export interface DevampCue extends TargetCueBase {
  type: 'devamp'
  /** slice = leave the current slice loop · cue = ignore slices, play to the end */
  devampMode: 'slice' | 'cue'
  /** start the next cue when the target reaches the end of the current slice */
  startNext: boolean
  /** with startNext: stop the target at the end of the slice */
  stopTarget: boolean
}
export interface GotoCue extends TargetCueBase {
  type: 'goto'
}
export interface TargetChangeCue extends TargetCueBase {
  type: 'target'
  newTargetId: string
}
export interface ArmCue extends TargetCueBase {
  type: 'arm'
}
export interface DisarmCue extends TargetCueBase {
  type: 'disarm'
}

export interface WaitCue extends CueBase {
  type: 'wait'
  duration: number
}

export interface MemoCue extends CueBase {
  type: 'memo'
}

export type NetworkProtocol = 'osc' | 'udp' | 'http'

export interface NetworkCue extends CueBase {
  type: 'network'
  protocol: NetworkProtocol
  host: string
  port: number
  /** OSC address, e.g. /cue/1/start */
  address: string
  /** OSC arguments, space separated: numbers become floats/ints, others strings */
  args: string
  /** UDP: the text sent */
  text: string
  /** UDP: what ends the text ('' = nothing) */
  textEnd: '' | 'cr' | 'lf' | 'crlf'
  url: string
  method: 'GET' | 'POST' | 'PUT'
  body: string
}

/** MIDI message sent by a MIDI cue: a channel message, MIDI Show Control, raw SysEx, or a
 * Standard MIDI File played to the output */
export type MidiOutKind = 'noteOn' | 'noteOff' | 'cc' | 'pc' | 'msc' | 'sysex' | 'file'

/** MIDI Show Control (MSC) message */
export interface MscMessage {
  /** 0–111 a device, 112–126 a group, 127 everyone */
  device: number
  /** command format: 0x01 lighting, 0x10 sound, 0x7f all types… */
  format: number
  /** 0x01 GO, 0x02 STOP, 0x03 RESUME, 0x04 TIMED_GO, 0x05 LOAD, 0x06 SET, 0x07 FIRE,
   * 0x08 ALL_OFF, 0x09 RESTORE, 0x0a RESET, 0x0b GO_OFF */
  command: number
  /** Q number, Q list, Q path (ASCII digits and dots; '' = left out) */
  q: string
  list: string
  path: string
}

export interface MidiOutCue extends CueBase {
  type: 'midi'
  /** '' = the workspace default MIDI output */
  outputId: string
  kind: MidiOutKind
  /** 1–16 */
  channel: number
  /** note / controller / program 0–127 */
  data1: number
  /** velocity / value 0–127 */
  data2: number
  /**
   * Note On / CC only: the cue stays running and sends the matching "off" (Note Off,
   * CC 0) when it is stopped, panicked or its duration ends (e.g. mixer fader start)
   */
  hold: boolean
  /** with hold: seconds, 0 = until stopped */
  duration: number
  /** kind 'msc' */
  msc: MscMessage
  /** kind 'sysex': the bytes in hex, "F0 7E 7F 06 01 F7" */
  sysex: string
  /** kind 'file': the .mid file and its length (seconds) */
  file: string
  fileName: string
  fileDuration: number
  fileRel?: string
}

export type TransportCue = StartCue | StopCue | PauseCue | LoadCue | ResetCue | DevampCue | GotoCue | TargetChangeCue | ArmCue | DisarmCue

/** frames per second of timecode; 29.97 = 29.97 drop-frame */
export type TimecodeRate = 24 | 25 | 29.97 | 30

/** Timecode cue: generates timecode while it runs, from `start` */
export interface TimecodeCue extends CueBase {
  type: 'timecode'
  /** MIDI Time Code on a MIDI output, or LTC (audio) on a bus */
  mode: 'mtc' | 'ltc'
  /** "HH:MM:SS:FF" */
  start: string
  fps: TimecodeRate
  /** seconds, 0 = until stopped */
  duration: number
  /** MTC: '' = the workspace default MIDI output */
  outputId: string
  /** LTC: the bus it plays on ('auto' = the list's) */
  bus: BusId | 'auto'
  /** LTC level in dB */
  level: number
}

/** Mic cue: an audio input on a bus while it runs (QLab) */
export interface MicCue extends CueBase {
  type: 'mic'
  /** the input's id (settings.inputs) */
  input: string
  /** 'auto' = the list's bus */
  bus: BusId | 'auto'
  /** dB */
  volume: number
  /** input channel (row) × cue output (column), dB; empty = default */
  matrix: Crosspoints
  outLevels: number[]
  outGangs?: string[]
  /** -1…1 (two outputs) */
  pan: number
  fadeIn: number
  fadeOut: number
  /** seconds, 0 = until stopped */
  duration: number
  /** effects on the input's channels (after the input's own), before the fader */
  effects?: FxSlot[]
}

export type Cue = AudioCue | VideoCue | TextCue | GroupCue | FadeCue | TransportCue | WaitCue | MemoCue | NetworkCue | MidiOutCue | TimecodeCue | MicCue
export type MediaCue = AudioCue | VideoCue
/** cues shown on the video outputs */
export type VisualCue = VideoCue | TextCue

export type ListKind = 'list' | 'cart'

export interface CueList {
  id: string
  name: string
  kind: ListKind
  cues: Cue[]
  playheadId: string | null
  /** cart grid size */
  rows: number
  cols: number
  /** bus for its cues set to "Automatic" (new lists → Bus 1, new carts → Instant) */
  bus: BusId
  /** video output new Video / Text cues of the list start on; missing = the show's (settings.videoTarget) */
  videoTarget?: string
  /** carts: what a new cue does to the same-kind ones playing in the cart; missing = overlap */
  transition?: TransitionMode
}

export interface OscSettings {
  enabled: boolean
  port: number
  /** '' = no passcode */
  passcode: string
}

/** timecode in (MIDI Time Code): cues with a timecode trigger fire as it runs over them */
export interface TimecodeSettings {
  enabled: boolean
  /** 'mtc': MIDI Time Code from a MIDI input; 'ltc': LTC on an audio input's channel */
  source: 'mtc' | 'ltc'
  /** MIDI input listened to; '' = all */
  midiInputId: string
  /** LTC: the audio input (settings.inputs) and which of its channels (0-based) */
  ltcInput: string
  ltcChannel: number
  /** rate of the trigger times (an incoming MTC also says its own) */
  fps: TimecodeRate
}

export interface MidiSettings {
  enabled: boolean
  /** '' = all inputs */
  inputId: string
  /** default output of MIDI cues; '' = the first one available */
  outputId: string
  /** optional workspace-level MIDI controls */
  go: MidiTrigger
  stop: MidiTrigger
  pause: MidiTrigger
  /** MIDI Show Control in: GO / STOP / RESUME / LOAD / ALL_OFF / RESET / GO_OFF, a Q number
   * = the cue with that number */
  msc?: MscIn
}

export interface MscIn {
  enabled: boolean
  /** this workspace's device ID (0–111); 127 = take every device's messages */
  device: number
}

/** "Preview" / audition output (headphones): previews play here instead of on air */
export interface AuditionSettings {
  enabled: boolean
  /** the audio patch it plays through */
  patchId: string
  volume: number
}

export interface ShowSettings {
  /** new cues of a type start from its template (QLab); see model/templates */
  templates?: Partial<Record<CueType, Partial<Cue>>>
  /** SHA-256 of the workspace passcode ('' / missing = none): leaving Show mode asks for it,
   * and the show opens in Show mode */
  passcodeHash?: string
  /** buses on one device wait for the slowest one's effects (default on) */
  alignBuses?: boolean
  /** effect presets saved in the show (by effect kind / plugin id) */
  fxPresets?: Record<string, import('./model/effects').FxPreset[]>
  /** audio patches, in order (at least one) */
  patches: AudioPatch[]
  /** audio inputs, in order */
  inputs: AudioInput[]

  buses: Record<BusId, BusSettings>

  audition: AuditionSettings
  /**
   * native engine: frames per audio block of each ASIO device (native device id → frames;
   * missing = driver default). WASAPI devices have none: Windows sets their period
   */
  audioBuffers: Record<string, number>
  /** native engine: sample rate of each ASIO device (missing = driver default); WASAPI follows Windows */
  audioRates: Record<string, number>
  /** LUFS that "Normalize" brings media cues to (through their trim) */
  loudnessTarget: number
  /** measure the loudness of media files as they are added */
  loudnessAuto: boolean
  /** keep every media cue at loudnessTarget: each new measurement (and a new target) sets its trim */
  loudnessAutoNormalize: boolean
  transition: TransitionMode
  /** crossfade / fade-out duration in seconds */
  transitionTime: number
  /** remove cues from the list once they have played */
  autoRemovePlayed: boolean
  /** double-clicking a cue list row starts the list from that cue (quick launches) */
  goOnDoubleClick: boolean
  /** fade used by panic / Stop All (seconds) */
  panicFade: number
  /** GO is ignored for this many ms after a press (double-GO protection) */
  goLockMs: number
  /** give new cues the next free number */
  autoNumber: boolean
  /** newest running cues at the top of the On air panel */
  activeNewestFirst: boolean
  /** destination given to new video and text cues */
  videoTarget: VideoTarget
  /** decode videos on the graphics card when it can (output window, desktop app) */
  videoHardwareDecode: boolean
  /** web outputs (pages served by CueRider at /out/<id>), in order */
  webOutputs: WebOutput[]
  /** output windows (the first is 'window'), in order */
  windowOutputs: WindowOutput[]
  /** NDI sources, in order */
  ndiOutputs: NdiOutput[]
  /** sources of the CueRider OBS plugin, in order */
  obsOutputs: ObsOutput[]
  /** sound output given to new video cues ('embed' = inside OBS, for OBS targets) */
  videoBus: BusId | 'auto' | 'embed'
  osc: OscSettings
  midi: MidiSettings
  timecode: TimecodeSettings

}

export interface Show {
  app: 'CueRider'
  version: 2
  /** the CueRider version that wrote the file (only in the file: set on save) */
  savedWith?: string
  name: string
  lists: CueList[]
  activeListId: string
  settings: ShowSettings
}

export const TARGETING_TYPES: CueType[] = ['fade', 'start', 'stop', 'pause', 'load', 'reset', 'devamp', 'goto', 'target', 'arm', 'disarm']

export function isMediaCue(c: Cue): c is MediaCue {
  return c.type === 'audio' || c.type === 'video'
}

/** end of the played part in file seconds (endAt 0 = end of file) */
export function mediaEnd(c: MediaCue, fileDur = c.fileDuration): number {
  return c.endAt > 0 ? c.endAt : fileDur
}

/** length of one pass in real seconds (trimmed, at the cue's rate) */
export function mediaLength(c: MediaCue): number {
  return Math.max(0, mediaEnd(c) - c.startAt) / (c.rate || 1)
}

/** a cue that plays a file of the computer's: media, or a MIDI cue on a .mid */
export type FileCue = MediaCue | MidiOutCue

/** media cues and MIDI-file cues: what Relink, Collect media and the missing-file check see */
export function hasFile(c: Cue): c is FileCue {
  return isMediaCue(c) || (c.type === 'midi' && c.kind === 'file')
}

export function isVisualCue(c: Cue): c is VisualCue {
  return c.type === 'video' || c.type === 'text'
}

export function isGroupCue(c: Cue): c is GroupCue {
  return c.type === 'group'
}

export function hasTarget(c: Cue): c is FadeCue | TransportCue {
  return TARGETING_TYPES.includes(c.type)
}
