/**
 * MIDI triggers (Web MIDI). Cues fire on Note On / Note Off / CC / Program Change;
 * optional workspace GO / Stop all / Pause all from MIDI; "learn" captures the next message.
 */
import { reactive, watch } from 'vue'
import type { MidiKind, MidiTrigger } from '../types'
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
  last: '',
  learning: false,
})

let access: MIDIAccess | null = null
let learnResolve: ((m: MidiMessage) => void) | null = null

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

export function startMidi(show: ReturnType<typeof useShowStore>, transport: ReturnType<typeof useTransportStore>) {
  if (!midiState.supported) return
  const settings = () => show.show.settings.midi

  function onMessage(ev: MIDIMessageEvent, inputId: string) {
    if (!ev.data) return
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
    midiState.inputs = []
    access.inputs.forEach((input) => {
      midiState.inputs.push({ id: input.id, name: input.name ?? input.id })
      input.onmidimessage = (ev) => onMessage(ev as MIDIMessageEvent, input.id)
    })
  }

  async function open() {
    if (access) return
    try {
      access = await navigator.requestMIDIAccess({ sysex: false })
      midiState.ready = true
      midiState.error = ''
      bind()
      access.onstatechange = () => bind()
    } catch (e) {
      midiState.error = String((e as Error).message ?? e)
    }
  }

  watch(
    () => settings().enabled,
    (on) => {
      if (on) open()
    },
    { immediate: true },
  )
}
