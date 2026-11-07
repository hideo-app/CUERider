/**
 * Text cue (titles / lower thirds) shown on the video output window or OBS.
 * Timing is kept here (there is no media); the output only renders and fades.
 */
import type { FadeSpec, Handle } from './handle'
import { Timer } from './handle'
import { videoBridge, type LinkedOutput } from './videoBridge'
import type { TextCue } from '../types'
import { fadeGeometry, geometryOf, setAll, type Geometry } from '../model/geometry'

export class TextProxy implements Handle, LinkedOutput {
  readonly iid: string
  private readonly cue: TextCue
  private readonly fadeIn: number
  private timer: Timer
  private finished = false
  private opacity: number
  /** position, scale, rotation now (followed through fades) */
  private geometry: Geometry | undefined
  private stopTimeout: ReturnType<typeof setTimeout> | null = null
  private started = false
  onEnded?: () => void
  /** non-fatal information for the operator (e.g. OBS not connected yet) */
  onNotice?: (msg: string) => void

  /** `already`: seconds it has been on (taken over after a page reload) */
  constructor(iid: string, cue: TextCue, fadeIn: number, already = 0) {
    this.iid = iid
    this.cue = JSON.parse(JSON.stringify(cue))
    this.fadeIn = fadeIn
    this.opacity = cue.opacity
    this.geometry = cue.geometry ? geometryOf(cue.geometry) : undefined
    // 0 = until stopped; the end fade-out happens inside the duration
    this.timer = new Timer(cue.duration > 0 ? cue.duration : Infinity, () => this.stop(this.cue.fadeOut), already)
  }

  get currentOpacity() {
    return this.opacity
  }

  get currentGeometry() {
    return this.geometry
  }

  /**
   * takes over a title an earlier page showed, instead of `start`: its time goes on from
   * `already`; `onOutput` = the output still shows it (else it is shown again, no fade)
   */
  adopt(opacity: number, onOutput: boolean, paused: boolean, geometry?: Geometry) {
    this.opacity = opacity
    if (geometry) this.geometry = geometryOf(geometry)
    this.timer.start()
    if (paused) this.timer.pause()
    this.started = true
    const b = videoBridge()
    b.link(this)
    if (!onOutput && b.ready[this.cue.target]) this.show(0)
  }


  get target() {
    return this.cue.target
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
    // the title runs here regardless and appears as soon as its output is there
    this.timer.start()
    this.started = true
    const ok = await b.ensureOutput(this.cue.target)
    if (this.finished) return
    b.link(this)
    if (ok) this.show(this.fadeIn)
    else this.onNotice?.(b.waitingMessage(this.cue.target))
  }

  private show(fadeIn: number) {
    this.send({ t: 'text', text: this.cue.text, style: this.cue.style, fadeIn, opacity: this.opacity, ...(this.geometry ? { geometry: this.geometry } : {}) })
  }

  remoteLost() {}

  remoteReady(playing: Set<string>) {
    if (this.started && !this.finished && !playing.has(this.iid)) this.show(0)
  }

  stop(fade: number) {
    if (this.finished) return
    this.timer.cancel()
    this.send({ t: 'stop', fade })
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.stopTimeout = setTimeout(() => this.finish(), Math.max(0, fade) * 1000 + 30)
  }

  fade(spec: FadeSpec) {
    // resolved here: the outputs get where it goes
    if (spec.opacity !== undefined) this.opacity = Math.max(0, Math.min(1, spec.relative ? this.opacity * spec.opacity : spec.opacity))
    if (spec.geometry) this.geometry = fadeGeometry(geometryOf(this.geometry), spec.geometry, spec.relative)
    if (spec.opacity !== undefined || spec.geometry) {
      const g = this.geometry
      const geometry = spec.geometry && g ? { x: g.x, y: g.y, scale: g.scale, scaleY: g.scaleY ?? g.scale, rotation: g.rotation, crop: g.crop } : undefined
      this.send({ t: 'fadeSpec', spec: { ...spec, opacity: spec.opacity !== undefined ? this.opacity : undefined, geometry, relative: false } })
    }
    if (spec.stopWhenDone) this.stop(spec.duration)
  }

  /** the cue's geometry was edited while it is shown: the output follows at once */
  setGeometry(g: Geometry | undefined) {
    if (this.finished) return
    this.geometry = g ? geometryOf(g) : undefined
    this.send({ t: 'fadeSpec', spec: { duration: 0, curve: 'linear', intensity: 0.5, relative: false, geometry: setAll(g), stopWhenDone: false } })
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
    videoBridge().unlink(this.iid)
    this.onEnded?.()
  }
}
