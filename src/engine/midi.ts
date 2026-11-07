/**
 * MIDI triggers (Web MIDI). Cues fire on Note On / Note Off / CC / Program Change;
 * optional workspace GO / Stop all / Pause all from MIDI; "learn" captures the next message.
 */
import { reactive, watch } from 'vue'
import type { MidiKind, MidiOutCue, MidiTrigger } from '../types'
import { t } from '../i18n'
import type { useShowStore } from '../stores/show'
import type { useTransportStore } from '../stores/transport'

export interface MidiMessage {
  kind: MidiKind
  channel: number
  data1: number
  data2: number
}

export const midiState = reactive({
  supported: typeof navigator !== 'undefined' && 'requestMIDIAccess' in navigator,
  ready: false,
  error: '',
  inputs: [] as { id: string; name: string }[],
  outputs: [] as { id: string; name: string }[],
  last: '',
  learning: false,
})

let access: MIDIAccess | null = null
let learnResolve: ((m: MidiMessage) => void) | null = null

/**
 * system messages (0xF0…0xFF: MIDI Time Code, SysEx) go to these listeners instead of the
 * cue triggers; `time` = when the message arrived (performance.now() clock)
 */
export type SystemListener = (data: Uint8Array, time: number, inputId: string) => void
const systemListeners = new Set<SystemListener>()
export function onSystemMessage(l: SystemListener): () => void {
  systemListeners.add(l)
  return () => systemListeners.delete(l)
}

export function parseMidi(data: Uint8Array): MidiMessage | null {
  if (data.length < 2) return null
  const status = data[0] & 0xf0
  const channel = (data[0] & 0x0f) + 1
  const d1 = data[1]
  const d2 = data[2] ?? 0
  switch (status) {
    case 0x90:
      return d2 === 0 ? { kind: 'noteOff', channel, data1: d1, data2: 0 } : { kind: 'noteOn', channel, data1: d1, data2: d2 }
    case 0x80:
      return { kind: 'noteOff', channel, data1: d1, data2: d2 }
    case 0xb0:
      return { kind: 'cc', channel, data1: d1, data2: d2 }
    case 0xc0:
      return { kind: 'pc', channel, data1: d1, data2: 0 }
  }
  return null
}

export function midiMatches(t: MidiTrigger, m: MidiMessage): boolean {
  if (!t.enabled || t.kind !== m.kind) return false
  if (t.channel && t.channel !== m.channel) return false
  if (t.data1 >= 0 && t.data1 !== m.data1) return false
  if (m.kind === 'pc') return true
  switch (t.data2Op) {
    case 'eq':
      return m.data2 === t.data2
    case 'gt':
      return m.data2 > t.data2
    case 'lt':
      return m.data2 < t.data2
    default:
      return true
  }
}

const clamp7 = (n: number) => Math.max(0, Math.min(127, Math.round(n) || 0))
const status = (kind: MidiOutCue['kind'], channel: number) =>
  ({ noteOff: 0x80, noteOn: 0x90, cc: 0xb0, pc: 0xc0 })[kind] | (Math.max(1, Math.min(16, Math.round(channel) || 1)) - 1)

/** bytes of a MIDI cue's message; `off` = the message that undoes a held Note On / CC */
export function midiCueBytes(c: Pick<MidiOutCue, 'kind' | 'channel' | 'data1' | 'data2'>, off = false): number[] {
  if (off) {
    if (c.kind === 'noteOn') return [status('noteOff', c.channel), clamp7(c.data1), 0]
    if (c.kind === 'cc') return [status('cc', c.channel), clamp7(c.data1), 0]
    return []
  }
  if (c.kind === 'pc') return [status('pc', c.channel), clamp7(c.data1)]
  return [status(c.kind, c.channel), clamp7(c.data1), clamp7(c.data2)]
}

/** only Note On and CC have an "off" to send when a held cue stops */
export function canHold(kind: MidiOutCue['kind']): boolean {
  return kind === 'noteOn' || kind === 'cc'
}

export function describeMidi(m: MidiMessage): string {
  const k = { noteOn: 'Note On', noteOff: 'Note Off', cc: 'CC', pc: 'Program' }[m.kind]
  return `${k} ch${m.channel} ${m.data1}${m.kind === 'pc' ? '' : ' / ' + m.data2}`
}

/** wait for the next incoming message (MIDI learn) */
export function learnMidi(): Promise<MidiMessage> {
  midiState.learning = true
  return new Promise((resolve) => {
    learnResolve = (m) => {
      midiState.learning = false
      resolve(m)
    }
  })
}

export function cancelLearn() {
  learnResolve = null
  midiState.learning = false
}

/** copy a learned message into a trigger */
export function applyLearned(t: MidiTrigger, m: MidiMessage) {
  t.enabled = true
  t.kind = m.kind
  t.channel = m.channel
  t.data1 = m.data1
  t.data2Op = m.kind === 'cc' ? 'eq' : 'any'
  t.data2 = m.data2
}

let accessPromise: Promise<MIDIAccess> | null = null

function listPorts() {
  if (!access) return
  midiState.inputs = []
  midiState.outputs = []
  access.inputs.forEach((i) => midiState.inputs.push({ id: i.id, name: i.name ?? i.id }))
  access.outputs.forEach((o) => midiState.outputs.push({ id: o.id, name: o.name ?? o.id }))
}

/** Web MIDI access, requested once (inputs and outputs share it) */
export async function getMidiAccess(): Promise<MIDIAccess> {
  if (access) return access
  if (!midiState.supported) throw new Error(t('settings.midiUnsupported'))
  // SysEx: MIDI Time Code full frames in and out (WebView2 grants it without asking)
  accessPromise ??= navigator.requestMIDIAccess({ sysex: true })
  try {
    access = await accessPromise
  } catch (e) {
    accessPromise = null
    midiState.error = String((e as Error).message ?? e)
    throw e
  }
  midiState.ready = true
  midiState.error = ''
  listPorts()
  // ports plugged in / out later (also when MIDI input triggers are off)
  access.addEventListener('statechange', listPorts)
  return access
}

/** sends bytes to an output ('' = the first one) */
export async function sendMidiBytes(outputId: string, bytes: number[]): Promise<void> {
  if (!bytes.length) return
  const a = await getMidiAccess()
  let out: MIDIOutput | undefined = outputId ? a.outputs.get(outputId) : undefined
  if (!out) a.outputs.forEach((o) => (out ??= outputId ? undefined : o))
  if (!out) throw new Error(outputId ? t('midiOut.portMissing') : t('midiOut.noPorts'))
  out.send(bytes)
}

/** an output ('' = the first one) for sending ahead of time (MIDI Time Code) */
export async function midiOutput(outputId: string): Promise<MIDIOutput> {
  const a = await getMidiAccess()
  let out: MIDIOutput | undefined = outputId ? a.outputs.get(outputId) : undefined
  if (!out) a.outputs.forEach((o) => (out ??= outputId ? undefined : o))
  if (!out) throw new Error(outputId ? t('midiOut.portMissing') : t('midiOut.noPorts'))
  return out
}

export function startMidi(show: ReturnType<typeof useShowStore>, transport: ReturnType<typeof useTransportStore>) {
  if (!midiState.supported) return
  const settings = () => show.show.settings.midi

  function onMessage(ev: MIDIMessageEvent, inputId: string) {
    if (!ev.data) return
    if (ev.data[0] >= 0xf0) {
      for (const l of systemListeners) l(ev.data, ev.timeStamp, inputId)
      return
    }
    const m = parseMidi(ev.data)
    if (!m) return
    midiState.last = describeMidi(m)
    if (learnResolve) {
      const r = learnResolve
      learnResolve = null
      r(m)
      return
    }
    const s = settings()
    if (!s.enabled || (s.inputId && s.inputId !== inputId)) return
    if (midiMatches(s.go, m)) transport.go()
    if (midiMatches(s.stop, m)) transport.panic()
    if (midiMatches(s.pause, m)) transport.togglePauseAll()
    for (const c of show.allCues) {
      const t = c.triggers.midi
      if (midiMatches(t, m)) transport.triggerCue(c)
      // hold-to-play: the matching Note Off releases a Note On trigger
      else if (c.triggers.onRelease && t.enabled && t.kind === 'noteOn' && m.kind === 'noteOff' && midiMatches({ ...t, kind: 'noteOff', data2Op: 'any' }, m)) transport.releaseCue(c)
    }
  }

  function bind() {
    if (!access) return
    listPorts()
    access.inputs.forEach((input) => {
      input.onmidimessage = (ev) => onMessage(ev as MIDIMessageEvent, input.id)
    })
  }

  let bound = false
  async function open() {
    if (bound) return
    try {
      await getMidiAccess()
      bound = true
      bind()
      access!.onstatechange = () => bind()
    } catch {
      /* midiState.error is set */
    }
  }

  // inputs are listened to for MIDI triggers and for timecode in
  watch(
    () => settings().enabled || show.show.settings.timecode.enabled,
    (on) => {
      if (on) open()
    },
    { immediate: true },
  )
}
