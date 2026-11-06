/**
 * Text cue (titles / lower thirds) shown on the video output window or OBS.
 * Timing is kept here (there is no media); the output only renders and fades.
 */
import type { FadeSpec, Handle } from './handle'
import { Timer } from './handle'
import { videoBridge } from './videoBridge'
import type { TextCue } from '../types'
import { t } from '../i18n'

export class TextProxy implements Handle {
  private readonly iid: string
  private readonly cue: TextCue
  private readonly fadeIn: number
  private timer: Timer
  private finished = false
  private opacity: number
  private stopTimeout: ReturnType<typeof setTimeout> | null = null
  onEnded?: () => void

  constructor(iid: string, cue: TextCue, fadeIn: number) {
    this.iid = iid
    this.cue = JSON.parse(JSON.stringify(cue))
    this.fadeIn = fadeIn
    this.opacity = cue.opacity
    // 0 = until stopped; the end fade-out happens inside the duration
    this.timer = new Timer(cue.duration > 0 ? cue.duration : Infinity, () => this.stop(this.cue.fadeOut))
  }

  get elapsed() {
    return this.timer.elapsed
  }
  get duration() {
    return this.cue.duration > 0 ? this.cue.duration + this.cue.fadeOut : 0
  }
  get paused() {
    return this.timer.paused
  }

  private send(m: Record<string, unknown> & { t: string }) {
    videoBridge().post({ ...m, target: this.cue.target, iid: this.iid } as never)
  }

  async start() {
    const b = videoBridge()
    if (!(await b.ensureOutput(this.cue.target)))
      throw new Error(this.cue.target === 'obs' ? t('err.obsNotConnected', { url: b.obsUrl || 'http://127.0.0.1:7531/obs' }) : t('err.outputUnavailable'))
    this.send({ t: 'text', text: this.cue.text, style: this.cue.style, fadeIn: this.fadeIn, opacity: this.opacity })
    this.timer.start()
  }

  stop(fade: number) {
    if (this.finished) return
    this.timer.cancel()
    this.send({ t: 'stop', fade })
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.stopTimeout = setTimeout(() => this.finish(), Math.max(0, fade) * 1000 + 30)
  }

  fadeTo(gain: number, seconds: number, stopWhenDone: boolean) {
    this.fade({ duration: seconds, curve: 'linear', intensity: 0.5, relative: false, opacity: gain, stopWhenDone })
  }

  fade(spec: FadeSpec) {
    if (spec.opacity !== undefined) {
      this.opacity = Math.max(0, Math.min(1, spec.relative ? this.opacity * spec.opacity : spec.opacity))
      this.send({ t: 'fadeSpec', spec: { ...spec, opacity: this.opacity, relative: false } })
    }
    if (spec.stopWhenDone) this.stop(spec.duration)
  }

  pause() {
    this.timer.pause()
  }
  resume() {
    this.timer.resume()
  }
  tick() {}

  private finish() {
    if (this.finished) return
    this.finished = true
    this.onEnded?.()
  }
}
