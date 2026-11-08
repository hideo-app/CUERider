/**
 * Timecode in: MIDI Time Code from a MIDI input, or LTC read by the audio engine from a
 * channel of an audio input (desktop app). Cues with a timecode trigger fire when
 * the incoming timecode runs over their time; a locate or a jump fires nothing (the cues
 * it skips stay where they are), as in QLab.
 */
import { computed, reactive, watch } from 'vue'
import { isTauri, tauriInvoke } from '../platform'
import type { useShowStore } from '../stores/show'
import type { useTransportStore } from '../stores/transport'
import { onSystemMessage } from './midi'
import { dueTimecodeCues, formatTc, framesToTc, MtcDecoder, nominal, tcTextFrames, tcToFrames, type TcFps } from './timecode'

/** a frame the engine read from LTC */
export interface LtcIn {
  h: number
  m: number
  s: number
  f: number
  fps: number
}

/** the LTC frame as a frame count at its rate */
export function ltcFrames(l: LtcIn): { frames: number; fps: TcFps } {
  const fps = ([24, 25, 29.97, 30] as const).find((r) => Math.abs(r - l.fps) < 0.01) ?? 25
  return { frames: tcToFrames({ h: l.h, m: l.m, s: l.s, f: l.f }, fps), fps }
}

/** what the top bar shows */
export const timecodeState = reactive({
  /** last frame heard (null = none yet) */
  frames: null as number | null,
  fps: 25 as TcFps,
  /** quarter frames are arriving */
  running: false,
  text: '',
})

/** no quarter frame for this long: the timecode stopped */
const STOP_MS = 250

export function startTimecode(show: ReturnType<typeof useShowStore>, transport: ReturnType<typeof useTransportStore>) {
  const decoder = new MtcDecoder()
  let prev: number | null = null
  let stopTimer: ReturnType<typeof setTimeout> | null = null
  let off: (() => void) | null = null

  type Cue = (typeof show.allCues)[number]
  /** cues with a timecode trigger and its time (follows the show's edits) */
  const timed = computed(() => {
    const out: { cue: Cue; time: string }[] = []
    for (const c of show.allCues) if (c.triggers.timecode?.enabled) out.push({ cue: c, time: c.triggers.timecode.time })
    return out
  })
  /** the last list in frames: frames arrive ~30 times a second, the cues rarely change */
  let cache: { from: typeof timed.value; fps: TcFps; list: { frames: number; cue: Cue }[] } | null = null
  /** cues with a timecode trigger, in frames at the rate being heard */
  function triggerCues(fps: TcFps) {
    const from = timed.value
    if (cache?.from === from && cache.fps === fps) return cache.list
    const list: { frames: number; cue: Cue }[] = []
    for (const { cue, time } of from) {
      const frames = tcTextFrames(time, fps)
      if (frames !== null) list.push({ frames, cue })
    }
    cache = { from, fps, list }
    return list
  }

  function heard(frames: number, fps: TcFps, locate: boolean) {
    timecodeState.frames = frames
    timecodeState.fps = fps
    timecodeState.text = formatTc(framesToTc(frames, fps), fps)
    if (locate) {
      // a locate: the position, nothing fires
      prev = frames
      return
    }
    timecodeState.running = true
    if (stopTimer) clearTimeout(stopTimer)
    stopTimer = setTimeout(() => {
      timecodeState.running = false
      prev = null
    }, STOP_MS)
    // up to a second of frames counts as running on (a late or lost message is no jump)
    for (const d of dueTimecodeCues(prev, frames, triggerCues(fps), nominal(fps))) transport.triggerCue(d.cue)
    prev = frames
  }

  // LTC frames from the engine (only while it reads an input for us)
  if (isTauri)
    void import('@tauri-apps/api/event').then(({ listen }) =>
      listen<LtcIn>('ltc-in', (ev) => {
        const s = show.show.settings.timecode
        if (!s.enabled || s.source !== 'ltc') return
        const { frames, fps } = ltcFrames(ev.payload)
        heard(frames, fps, false)
      }),
    )

  function listen() {
    off?.()
    const s = show.show.settings.timecode
    if (s.source === 'ltc') {
      // the engine reads the input; stopped when it changes or is turned off
      void tauriInvoke('ltc_listen', { input: s.ltcInput, channel: s.ltcChannel }).catch(() => {})
      off = () => void tauriInvoke('ltc_listen', { input: '', channel: 0 }).catch(() => {})
      return
    }
    off = onSystemMessage((data, _time, inputId) => {
      const s = show.show.settings.timecode
      if (!s.enabled || (s.midiInputId && s.midiInputId !== inputId)) return
      const f = data[0] === 0xf1 && data.length >= 2 ? decoder.quarter(data[1]) : data[0] === 0xf0 ? decoder.sysex(data) : null
      if (f) heard(f.frames, f.fps, f.locate)
    })
  }

  watch(
    () => {
      const s = show.show.settings.timecode
      return s.enabled ? `${s.source}|${s.ltcInput}|${s.ltcChannel}` : ''
    },
    (on) => {
      if (on) listen()
      else {
        off?.()
        off = null
        prev = null
        timecodeState.running = false
        timecodeState.frames = null
        timecodeState.text = ''
      }
    },
    { immediate: true },
  )
}
