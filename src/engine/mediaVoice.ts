import type { Handle } from './handle'
import { dbToGain } from '../utils/format'
import { t } from '../i18n'

export interface VoiceOptions {
  url: string
  volumeDb: number
  startAt: number
  endAt: number
  fadeIn: number
  fadeOut: number
  loop: boolean
  pan: number
  /** start this many seconds after startAt (Load to time) */
  offset?: number
}

/**
 * One playing media element routed through Web Audio:
 * element → MediaElementSource → StereoPanner → Gain → destination
 * Fades use AudioParam ramps, so they run on the audio thread and stay smooth
 * even when the UI is busy or the window is in background.
 */
export class MediaVoice implements Handle {
  readonly el: HTMLMediaElement
  private ctx: AudioContext
  private source: MediaElementAudioSourceNode | null = null
  private gain: GainNode
  private panner: StereoPannerNode
  private opts: VoiceOptions
  private finished = false
  private autoFadeStarted = false
  /** the automatic end-of-file fade is running (undone if the user seeks back) */
  private endFading = false
  /** a manual fade/stop was requested: seeking must not undo it */
  private manualFade = false
  private stopTimeout: ReturnType<typeof setTimeout> | null = null
  private _paused = false
  onEnded?: () => void
  onError?: (msg: string) => void
  /** when false the element keeps its source after ending (video "hold last frame") */
  unloadOnEnd = true

  constructor(ctx: AudioContext, destination: AudioNode, el: HTMLMediaElement, opts: VoiceOptions) {
    this.ctx = ctx
    this.el = el
    this.opts = opts
    this.gain = ctx.createGain()
    this.panner = ctx.createStereoPanner()
    this.panner.pan.value = Math.max(-1, Math.min(1, opts.pan || 0))
    this.panner.connect(this.gain)
    this.gain.connect(destination)
    el.crossOrigin = 'anonymous'
    el.preload = 'auto'
    el.addEventListener('ended', this.handleEnded)
    el.addEventListener('error', this.handleError)
  }

  get elapsed(): number {
    return Math.max(0, this.el.currentTime - this.opts.startAt)
  }

  get end(): number {
    const d = isFinite(this.el.duration) ? this.el.duration : 0
    return this.opts.endAt > 0 ? (d ? Math.min(this.opts.endAt, d) : this.opts.endAt) : d
  }

  get duration(): number {
    const e = this.end
    return e > 0 ? Math.max(0, e - this.opts.startAt) : 0
  }

  get paused() {
    return this._paused
  }

  private get targetGain() {
    return dbToGain(this.opts.volumeDb)
  }

  async start(): Promise<void> {
    if (this.ctx.state === 'suspended') await this.ctx.resume()
    this.el.src = this.opts.url
    if (!this.source) {
      this.source = this.ctx.createMediaElementSource(this.el)
      this.source.connect(this.panner)
    }
    await new Promise<void>((resolve, reject) => {
      if (this.el.readyState >= 1) return resolve()
      const ok = () => {
        cleanup()
        resolve()
      }
      const ko = () => {
        cleanup()
        reject(new Error(t('err.mediaLoad')))
      }
      const cleanup = () => {
        this.el.removeEventListener('loadedmetadata', ok)
        this.el.removeEventListener('error', ko)
      }
      this.el.addEventListener('loadedmetadata', ok)
      this.el.addEventListener('error', ko)
    })
    const from = this.opts.startAt + (this.opts.offset ?? 0)
    if (from > 0) this.el.currentTime = from
    const now = this.ctx.currentTime
    const g = this.gain.gain
    g.cancelScheduledValues(now)
    if (this.opts.fadeIn > 0) {
      g.setValueAtTime(0, now)
      g.linearRampToValueAtTime(this.targetGain, now + this.opts.fadeIn)
    } else {
      g.setValueAtTime(this.targetGain, now)
    }
    await this.el.play()
  }

  /** called periodically by the transport */
  tick() {
    if (this.finished || this._paused) return
    const end = this.end
    if (end <= 0) return
    const t = this.el.currentTime
    if (t >= end - 0.01) {
      if (this.opts.loop) {
        this.el.currentTime = this.opts.startAt
        return
      }
      this.finish()
      return
    }
    if (!this.opts.loop && this.opts.fadeOut > 0 && !this.autoFadeStarted) {
      const remaining = end - t
      if (remaining <= this.opts.fadeOut) {
        this.autoFadeStarted = true
        this.endFading = true
        this.ramp(0, remaining)
      }
    }
  }

  private ramp(value: number, seconds: number) {
    const now = this.ctx.currentTime
    const g = this.gain.gain
    const current = g.value
    g.cancelScheduledValues(now)
    g.setValueAtTime(current, now)
    if (seconds <= 0) g.setValueAtTime(value, now)
    else g.linearRampToValueAtTime(value, now + seconds)
  }

  fadeTo(gain: number, seconds: number, stopWhenDone: boolean) {
    if (this.finished) return
    this.autoFadeStarted = true
    this.manualFade = true
    this.endFading = false
    this.ramp(gain, seconds)
    if (stopWhenDone) this.scheduleFinish(seconds)
  }

  /** jump to a position (seconds from the trimmed start) */
  seek(t: number) {
    if (this.finished) return
    const end = this.end
    const max = end > 0 ? end - this.opts.startAt - 0.05 : Infinity
    this.el.currentTime = this.opts.startAt + Math.max(0, Math.min(t, max))
    if (this.endFading && !this.manualFade) {
      // rewound out of the end fade: restore level and re-arm it
      this.endFading = false
      this.autoFadeStarted = false
      this.ramp(this.targetGain, 0.05)
    }
  }

  stop(fade: number) {
    if (this.finished) return
    if (fade <= 0) return this.finish()
    this.fadeTo(0, fade, true)
  }

  private scheduleFinish(seconds: number) {
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.stopTimeout = setTimeout(() => this.finish(), seconds * 1000 + 30)
  }

  pause() {
    if (this.finished || this._paused) return
    this._paused = true
    this.el.pause()
  }

  resume() {
    if (this.finished || !this._paused) return
    this._paused = false
    this.el.play().catch(() => {})
  }

  private handleEnded = () => {
    if (this.opts.loop) {
      this.el.currentTime = this.opts.startAt
      this.el.play().catch(() => {})
    } else this.finish()
  }

  private handleError = () => {
    if (this.finished) return
    this.onError?.(this.el.error?.message || t('err.playback'))
    this.finish()
  }

  private finish() {
    if (this.finished) return
    this.finished = true
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.el.pause()
    this.el.removeEventListener('ended', this.handleEnded)
    this.el.removeEventListener('error', this.handleError)
    try {
      this.source?.disconnect()
      this.gain.disconnect()
      this.panner.disconnect()
    } catch {
      /* already disconnected */
    }
    if (this.unloadOnEnd) {
      this.el.removeAttribute('src')
      this.el.load()
    }
    this.onEnded?.()
  }
}
