/**
 * Timecode in: MIDI Time Code from a MIDI input. Cues with a timecode trigger fire when
 * the incoming timecode runs over their time; a locate or a jump fires nothing (the cues
 * it skips stay where they are), as in QLab.
 */
import { reactive, watch } from 'vue'
import type { useShowStore } from '../stores/show'
import type { useTransportStore } from '../stores/transport'
import { onSystemMessage } from './midi'
import { dueTimecodeCues, formatTc, framesToTc, MtcDecoder, nominal, tcTextFrames, type TcFps } from './timecode'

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

  /** cues with a timecode trigger, in frames at the rate being heard */
  function triggerCues(fps: TcFps) {
    const out: { frames: number; cue: (typeof show.allCues)[number] }[] = []
    for (const c of show.allCues) {
      const tr = c.triggers.timecode
      if (!tr?.enabled) continue
      const frames = tcTextFrames(tr.time, fps)
      if (frames !== null) out.push({ frames, cue: c })
    }
    return out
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

  function listen() {
    off?.()
    off = onSystemMessage((data, _time, inputId) => {
      const s = show.show.settings.timecode
      if (!s.enabled || (s.midiInputId && s.midiInputId !== inputId)) return
      const f = data[0] === 0xf1 && data.length >= 2 ? decoder.quarter(data[1]) : data[0] === 0xf0 ? decoder.sysex(data) : null
      if (f) heard(f.frames, f.fps, f.locate)
    })
  }

  watch(
    () => show.show.settings.timecode.enabled,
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
