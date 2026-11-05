/** Common interface for anything that "runs" after a cue is fired */
export interface Handle {
  readonly elapsed: number
  /** total length in seconds, 0 = unknown / infinite (loop) */
  readonly duration: number
  readonly paused: boolean
  start(): Promise<void>
  stop(fade: number): void
  fadeTo(gain: number, duration: number, stopWhenDone: boolean): void
  pause(): void
  resume(): void
  /** optional: jump to a position in seconds (media only) */
  seek?(t: number): void
  tick(): void
  onEnded?: () => void
}

/** Pausable countdown timer based on performance.now() */
export class Timer {
  private startedAt = 0
  private accumulated = 0
  private timeout: ReturnType<typeof setTimeout> | null = null
  private _paused = false
  private done = false
  readonly duration: number
  private readonly cb: () => void

  constructor(duration: number, cb: () => void) {
    this.duration = duration
    this.cb = cb
  }

  get elapsed(): number {
    if (this.done) return this.duration
    if (this._paused) return this.accumulated
    return this.accumulated + (performance.now() - this.startedAt) / 1000
  }

  get paused() {
    return this._paused
  }

  start() {
    this.startedAt = performance.now()
    this.schedule()
  }

  private schedule() {
    const remaining = Math.max(0, this.duration - this.accumulated)
    this.timeout = setTimeout(() => {
      this.done = true
      this.cb()
    }, remaining * 1000)
  }

  pause() {
    if (this._paused || this.done) return
    this.accumulated += (performance.now() - this.startedAt) / 1000
    this._paused = true
    if (this.timeout) clearTimeout(this.timeout)
  }

  resume() {
    if (!this._paused || this.done) return
    this._paused = false
    this.startedAt = performance.now()
    this.schedule()
  }

  cancel() {
    this.done = true
    if (this.timeout) clearTimeout(this.timeout)
  }
}

/** Handle for Wait and Fade cues: just a timer with an optional side effect */
export class TimerHandle implements Handle {
  private timer: Timer
  onEnded?: () => void
  private ended = false

  constructor(duration: number) {
    this.timer = new Timer(duration, () => this.finish())
  }

  get elapsed() {
    return this.timer.elapsed
  }
  get duration() {
    return this.timer.duration
  }
  get paused() {
    return this.timer.paused
  }

  async start() {
    if (this.timer.duration <= 0) {
      queueMicrotask(() => this.finish())
      return
    }
    this.timer.start()
  }

  private finish() {
    if (this.ended) return
    this.ended = true
    this.timer.cancel()
    this.onEnded?.()
  }

  stop() {
    this.finish()
  }
  fadeTo() {}
  pause() {
    this.timer.pause()
  }
  resume() {
    this.timer.resume()
  }
  tick() {}
}
