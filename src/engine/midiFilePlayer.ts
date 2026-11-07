/**
 * MIDI cue on a Standard MIDI File: its events go to a MIDI output on time. They are sent a
 * little ahead with Web MIDI timestamps (a steady pace whatever the page is doing); pause,
 * stop and the end silence what is still sounding.
 */
import type { Handle } from './handle'
import { parseMidiFile, silence, trackNotes, type MidiFileData } from './midiFile'

/** events sent this far ahead */
const AHEAD_S = 0.25
const TICK_MS = 50

/** what the player sends to: a Web MIDI output (send with a timestamp) */
export interface MidiSink {
  send(data: number[], timestamp?: number): void
  /** drops what was sent ahead and not played yet (Web MIDI) */
  clear?(): void
}

export class MidiFileHandle implements Handle {
  private data: MidiFileData | null = null
  /** the next event to send */
  private next = 0
  /** performance.now() of the file's time 0 (while running) */
  private origin = 0
  private pausedAt = 0
  private _paused = false
  private done = false
  private timer: ReturnType<typeof setInterval> | null = null
  private readonly held = new Set<number>()
  onEnded?: () => void

  private readonly load: () => Promise<ArrayBuffer>
  private readonly sink: () => Promise<MidiSink>
  private readonly knownDuration: number

  /** `load`: the file's bytes; `sink`: the output (both asked for at start) */
  constructor(load: () => Promise<ArrayBuffer>, sink: () => Promise<MidiSink>, knownDuration = 0) {
    this.load = load
    this.sink = sink
    this.knownDuration = knownDuration
  }

  private out: MidiSink | null = null

  get duration() {
    return this.data?.duration ?? this.knownDuration
  }
  get paused() {
    return this._paused
  }
  get elapsed() {
    if (!this.origin) return 0
    const t = ((this._paused ? this.pausedAt : performance.now()) - this.origin) / 1000
    return Math.max(0, Math.min(t, this.duration || t))
  }

  async start(): Promise<void> {
    const [buf, out] = await Promise.all([this.load(), this.sink()])
    this.data = parseMidiFile(buf)
    this.out = out
    if (this.done) return
    this.origin = performance.now()
    this.run()
  }

  private run() {
    this.pump()
    this.timer = setInterval(() => this.pump(), TICK_MS)
  }

  /** sends what falls in the next AHEAD_S; ends after the last event */
  private pump() {
    if (!this.data || !this.out || this._paused || this.done) return
    const now = performance.now()
    const until = (now - this.origin) / 1000 + AHEAD_S
    const ev = this.data.events
    while (this.next < ev.length && ev[this.next].time <= until) {
      const e = ev[this.next++]
      trackNotes(this.held, e.bytes)
      this.out.send(e.bytes, this.origin + e.time * 1000)
    }
    if (this.next >= ev.length && (now - this.origin) / 1000 >= this.data.duration) this.finish(false)
  }

  private quiet() {
    // what was sent ahead and not yet played is dropped; what sounds gets its note off
    this.out?.clear?.()
    for (const b of silence(this.held)) this.out?.send(b)
    this.held.clear()
  }

  pause() {
    if (this._paused || this.done) return
    this._paused = true
    this.pausedAt = performance.now()
    // the events already sent ahead play anyway: next time, from the first not yet due
    const t = (this.pausedAt - this.origin) / 1000
    if (this.data) this.next = this.data.events.findIndex((e) => e.time > t)
    if (this.next < 0) this.next = this.data?.events.length ?? 0
    this.quiet()
  }

  resume() {
    if (!this._paused || this.done) return
    this.origin += performance.now() - this.pausedAt
    this._paused = false
  }

  seek(t: number) {
    if (!this.data || this.done) return
    const now = performance.now()
    this.quiet()
    this.origin = now - Math.max(0, t) * 1000
    if (this._paused) this.pausedAt = now
    this.next = this.data.events.findIndex((e) => e.time >= t)
    if (this.next < 0) this.next = this.data.events.length
  }

  stop(_fade: number) {
    this.finish(true)
  }

  tick() {}

  private finish(cut: boolean) {
    if (this.done) return
    this.done = true
    if (this.timer) clearInterval(this.timer)
    if (cut || this.held.size) this.quiet()
    this.onEnded?.()
  }
}
