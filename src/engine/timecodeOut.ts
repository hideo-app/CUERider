/**
 * Timecode cue: generates timecode from its start time while it runs.
 * - MTC: quarter frames on a MIDI output, queued ~100 ms ahead with timestamps (the MIDI
 *   driver sends them on time, whatever the UI thread is doing); a full frame on start,
 *   seek and resume
 * - LTC: an audio signal made by the native engine, on a bus
 * Its clock is its own: elapsed time from the start, minus pauses.
 */
import type { Handle } from './handle'
import type { TimecodeCue } from '../types'
import { nativeAudio, nextVoiceId } from './nativeAudio'
import type { EngineBusId } from './audioEngine'
import { framesToTc, frameSeconds, fullFrame, quarterFrames, tcTextFrames, type TcFps } from './timecode'

/** what a generator does with the clock (MTC sender, LTC voice) */
export interface TcGenerator {
  /** before the first frame (open the MIDI output…); a throw fails the cue */
  prepare?(): Promise<void>
  /** run from `frame` (label number), `at` = performance.now() of that frame */
  run(frame: number, at: number): void
  /** stop sending (pause / stop); `locate` = where it is now */
  halt(locate: number | null): void
  /** gone for good */
  dispose(): void
}

export class TimecodeHandle implements Handle {
  private startedAt = 0
  private started = false
  private pausedAt = 0
  private _paused = false
  private done = false
  private endTimer: ReturnType<typeof setTimeout> | null = null
  private origin: number
  private fps: TcFps
  readonly duration: number
  onEnded?: () => void

  private gen: TcGenerator

  constructor(cue: Pick<TimecodeCue, 'start' | 'fps' | 'duration'>, gen: TcGenerator) {
    this.gen = gen
    this.fps = cue.fps
    this.origin = tcTextFrames(cue.start, cue.fps) ?? 0
    this.duration = cue.duration > 0 ? cue.duration : 0
  }

  get paused() {
    return this._paused
  }

  get elapsed(): number {
    if (!this.started) return 0
    return ((this._paused ? this.pausedAt : performance.now()) - this.startedAt) / 1000
  }

  /** timecode frame at `elapsed` seconds */
  private frameAt(elapsed: number): number {
    return this.origin + Math.floor(elapsed / frameSeconds(this.fps) + 1e-6)
  }

  private go(elapsed: number) {
    const now = performance.now()
    this.started = true
    this.startedAt = now - elapsed * 1000
    // from the next frame boundary
    const f = this.frameAt(elapsed)
    const at = this.startedAt + (f - this.origin) * frameSeconds(this.fps) * 1000
    this.gen.run(f, at)
    this.armEnd()
  }

  private armEnd() {
    if (this.endTimer) clearTimeout(this.endTimer)
    this.endTimer = null
    if (this.duration > 0) this.endTimer = setTimeout(() => this.stop(0), Math.max(0, (this.duration - this.elapsed) * 1000))
  }

  async start() {
    await this.gen.prepare?.()
    this.go(0)
  }

  /**
   * taken over after a page reload, instead of `start`: the clock goes on from `elapsed`.
   * `live` = the generator still runs (LTC in the engine); otherwise it starts again there
   * (MTC: a full frame, then the quarter frames)
   */
  async adopt(elapsed: number, paused: boolean, live: boolean) {
    await this.gen.prepare?.()
    if (live) {
      this.started = true
      this.startedAt = performance.now() - elapsed * 1000
      this.armEnd()
    } else this.go(elapsed)
    if (paused) this.pause()
  }

  tick() {}

  pause() {
    if (this._paused || this.done) return
    this.pausedAt = performance.now()
    this._paused = true
    if (this.endTimer) clearTimeout(this.endTimer)
    this.gen.halt(this.frameAt(this.elapsed))
  }

  resume() {
    if (!this._paused || this.done) return
    const e = this.elapsed
    this._paused = false
    this.go(e)
  }

  seek(time: number) {
    if (this.done) return
    const t = Math.max(0, this.duration > 0 ? Math.min(time, this.duration) : time)
    if (this._paused) {
      this.startedAt = this.pausedAt - t * 1000
      this.gen.halt(this.frameAt(t))
    } else this.go(t)
  }

  stop(_fade: number) {
    if (this.done) return
    this.done = true
    if (this.endTimer) clearTimeout(this.endTimer)
    this.gen.halt(null)
    this.gen.dispose()
    this.onEnded?.()
  }
}

/** quarter frames queued this far ahead */
const AHEAD_MS = 100
const TICK_MS = 20

/** MIDI Time Code on an output: `send(bytes, at)` sends at a performance.now() time (0 = now) */
export class MtcGenerator implements TcGenerator {
  private timer: ReturnType<typeof setInterval> | null = null
  /** quarter frames queued since `run` */
  private sent = 0
  private frame = 0
  private at = 0

  private fps: TcFps
  private send: (bytes: number[], at: number) => void
  /** drops what is queued and not sent yet (MIDIOutput.clear) */
  private clear: () => void
  readonly prepare?: () => Promise<void>

  constructor(fps: TcFps, send: (bytes: number[], at: number) => void, clear: () => void = () => {}, prepare?: () => Promise<void>) {
    this.fps = fps
    this.send = send
    this.clear = clear
    this.prepare = prepare
  }

  run(frame: number, at: number) {
    this.halt(null)
    this.frame = frame
    this.at = at
    this.sent = 0
    // where it starts, at once (receivers locate there), then the running quarter frames
    this.send(fullFrame(framesToTc(frame, this.fps), this.fps), 0)
    this.pump()
    this.timer = setInterval(() => this.pump(), TICK_MS)
  }

  /** queue the quarter frames due before now + AHEAD_MS */
  private pump() {
    const q = (frameSeconds(this.fps) * 1000) / 4
    const until = performance.now() + AHEAD_MS
    while (this.at + this.sent * q <= until) {
      const k = this.sent
      // a set of eight quarter frames spans two frames and carries its first one
      const set = quarterFrames(framesToTc(this.frame + 2 * Math.floor(k / 8), this.fps), this.fps)
      this.send(set[k % 8], this.at + k * q)
      this.sent++
    }
  }

  halt(locate: number | null) {
    if (this.timer) {
      clearInterval(this.timer)
      this.clear()
    }
    this.timer = null
    if (locate !== null) this.send(fullFrame(framesToTc(locate, this.fps), this.fps), 0)
  }

  dispose() {
    this.halt(null)
  }
}

/** LTC: a voice of the native engine; a new one from each new position */
export class LtcGenerator implements TcGenerator {
  private id = 0

  private fps: TcFps
  private bus: EngineBusId
  private levelDb: number
  private onError: (msg: string) => void
  /** the instance it belongs to, told to the engine (a reloaded page finds the voice by it) */
  private tag: string

  constructor(fps: TcFps, bus: EngineBusId, levelDb: number, onError: (msg: string) => void, tag = '') {
    this.fps = fps
    this.bus = bus
    this.levelDb = levelDb
    this.onError = onError
    this.tag = tag
  }

  /** the LTC voice an earlier page started, still playing */
  attach(id: number) {
    this.id = id
  }

  run(frame: number) {
    this.halt(null)
    const id = nextVoiceId()
    this.id = id
    nativeAudio()
      .playLtc({ id, bus: this.bus, fps: this.fps, startFrame: frame, levelDb: this.levelDb, tag: this.tag })
      .catch((e) => this.onError(String((e as Error)?.message ?? e)))
  }

  halt(_locate: number | null) {
    if (this.id) nativeAudio().control(this.id, { op: 'stop', fade: 0 })
    this.id = 0
  }

  dispose() {
    this.halt(null)
  }
}
