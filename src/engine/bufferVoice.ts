/**
 * Sample-accurate playback for cues with loops / slices (beds, vamps).
 * The file is decoded to an AudioBuffer and every pass of the SegmentPlan is scheduled
 * back-to-back on the audio clock, so loops have no gap. Rate changes pitch here
 * ("preserve pitch" needs the media-element engine).
 */
import type { FadeSpec, Handle } from './handle'
import { dbToGain, gainToDb } from '../utils/format'
import { t } from '../i18n'
import { SegmentPlan, buildSegments, type Pass } from './segments'
import { gainCurve, rampParam, valueCurve } from './curves'
import type { VoiceOptions } from './mediaVoice'

const cache = new Map<string, Promise<AudioBuffer>>()
const CACHE_MAX = 8

function loadBuffer(ctx: BaseAudioContext, url: string): Promise<AudioBuffer> {
  let p = cache.get(url)
  if (!p) {
    p = fetch(url)
      .then((r) => {
        if (!r.ok) throw new Error(t('err.mediaLoad'))
        return r.arrayBuffer()
      })
      .then((b) => ctx.decodeAudioData(b))
    cache.set(url, p)
    p.catch(() => cache.delete(url))
    if (cache.size > CACHE_MAX) cache.delete(cache.keys().next().value!)
  }
  return p
}

interface Scheduled {
  pass: Pass
  node: AudioBufferSourceNode
  /** audio-clock start / end */
  when: number
  endWhen: number
  /** file offset where this node starts */
  from: number
  /** played file seconds before this pass */
  before: number
  /** plan state right after this pass was taken (restore point for pause / devamp) */
  planAfter: SegmentPlan
}

/** a whole decoded file must fit comfortably in memory */
export const BUFFER_MAX_SECONDS = 15 * 60

export class BufferVoice implements Handle {
  private ctx: AudioContext
  private opts: VoiceOptions
  private buffer: AudioBuffer | null = null
  private plan = new SegmentPlan([], 1)
  private queue: Scheduled[] = []
  private level: GainNode
  private duckNode: GainNode
  private trimNode: GainNode
  private panner: StereoPannerNode
  private finished = false
  private _paused = false
  private pausedAt = 0
  private endWhen = 0
  private endFading = false
  private manualFade = false
  private stopTimeout: ReturnType<typeof setTimeout> | null = null
  private devampCb: (() => void) | null = null
  private devampAt = Infinity
  private rate: number
  onEnded?: () => void
  onError?: (msg: string) => void

  constructor(ctx: AudioContext, destination: AudioNode, opts: VoiceOptions) {
    this.ctx = ctx
    this.opts = opts
    this.rate = opts.rate && opts.rate > 0 ? opts.rate : 1
    this.level = ctx.createGain()
    this.duckNode = ctx.createGain()
    this.trimNode = ctx.createGain()
    this.trimNode.gain.value = dbToGain(opts.trimDb ?? 0)
    this.panner = ctx.createStereoPanner()
    this.panner.pan.value = Math.max(-1, Math.min(1, opts.pan || 0))
    this.panner.connect(this.level).connect(this.duckNode).connect(this.trimNode).connect(destination)
  }

  private get fileEnd() {
    const d = this.buffer?.duration ?? 0
    return this.opts.endAt > 0 ? Math.min(this.opts.endAt, d) : d
  }

  get elapsed(): number {
    if (this._paused) return this.pausedAt
    const now = this.ctx.currentTime
    const cur = this.queue.find((s) => now >= s.when && now < s.endWhen) ?? this.queue[0]
    if (!cur) return 0
    return (cur.before + Math.max(0, now - cur.when) * this.rate + (cur.from - cur.pass.start)) / this.rate
  }

  get duration(): number {
    return this.plan.totalTime() / this.rate
  }

  get paused() {
    return this._paused
  }

  get levelDb() {
    return gainToDb(this.level.gain.value)
  }

  async start(): Promise<void> {
    if (this.ctx.state === 'suspended') await this.ctx.resume()
    this.buffer = await loadBuffer(this.ctx, this.opts.url)
    const playCount = this.opts.playCount ?? (this.opts.loop ? 0 : 1)
    this.plan = new SegmentPlan(buildSegments(this.opts.startAt, this.fileEnd, this.opts.slices ?? [], this.opts.firstSlicePlayCount ?? 1), playCount)
    const now = this.ctx.currentTime + 0.03
    const g = this.level.gain
    g.cancelScheduledValues(0)
    if (this.opts.fadeIn > 0) {
      g.setValueAtTime(0, now)
      g.linearRampToValueAtTime(dbToGain(this.opts.volumeDb), now + this.opts.fadeIn)
    } else g.setValueAtTime(dbToGain(this.opts.volumeDb), now)
    const offset = this.opts.offset ?? 0
    const p = offset > 0 ? this.plan.restartAt(this.opts.startAt + offset) : this.plan.next()
    if (!p) throw new Error(t('err.playback'))
    this.schedule(p, offset > 0 ? this.opts.startAt + offset : p.start, now, 0)
    this.fillAhead()
  }

  private schedule(pass: Pass, from: number, when: number, before: number) {
    const node = this.ctx.createBufferSource()
    node.buffer = this.buffer
    node.playbackRate.value = this.rate
    node.connect(this.panner)
    const len = Math.max(0, pass.end - from)
    node.start(when, from, len)
    this.queue.push({ pass, node, when, endWhen: when + len / this.rate, from, before, planAfter: this.plan.clone() })
  }

  /** keep the next pass scheduled just before the current one ends */
  private fillAhead() {
    if (this.finished || this._paused) return
    const last = this.queue[this.queue.length - 1]
    if (!last || this.endWhen) return
    if (last.endWhen - this.ctx.currentTime > 0.5) return
    const next = this.plan.next()
    if (!next) {
      this.endWhen = last.endWhen
      this.armEndFade()
      return
    }
    const before = last.before + (last.pass.end - last.from)
    this.schedule(next, next.start, last.endWhen, before)
  }

  private armEndFade() {
    const fo = this.opts.fadeOut
    if (fo <= 0 || this.manualFade || this.endFading) return
    this.endFading = true
    const at = Math.max(this.ctx.currentTime, this.endWhen - fo)
    const g = this.level.gain
    g.cancelScheduledValues(at)
    g.setValueAtTime(g.value, at)
    g.linearRampToValueAtTime(0, this.endWhen)
  }

  tick() {
    if (this.finished || this._paused) return
    const now = this.ctx.currentTime
    // drop finished passes, keep the current one
    while (this.queue.length > 1 && this.queue[0].endWhen <= now) this.queue.shift()
    if (this.devampCb && now >= this.devampAt) {
      const cb = this.devampCb
      this.devampCb = null
      cb()
    }
    this.fillAhead()
    if (this.endWhen && now >= this.endWhen) this.finish()
  }

  /** cancel passes that have not started yet and roll the plan back */
  private cancelFuture(): Scheduled | null {
    const now = this.ctx.currentTime
    let cut: Scheduled | null = null
    while (this.queue.length > 1 && this.queue[this.queue.length - 1].when > now) {
      const s = this.queue.pop()!
      s.node.stop()
      s.node.disconnect()
      cut = s
    }
    const cur = this.queue[this.queue.length - 1] ?? null
    if (cut && cur) this.plan = cur.planAfter.clone()
    this.endWhen = 0
    return cur
  }

  devamp(mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    const cur = this.cancelFuture()
    this.plan.devamp(mode)
    this.devampCb = onSliceEnd ?? null
    this.devampAt = cur ? cur.endWhen : this.ctx.currentTime
    this.fillAhead()
  }

  private rampLevel(gain: number, seconds: number, curve: FadeSpec['curve'], intensity = 0.5) {
    rampParam(this.level.gain, this.ctx, gainCurve(this.level.gain.value, gain, curve, intensity), seconds)
  }

  fadeTo(gain: number, seconds: number, stopWhenDone: boolean) {
    this.fade({ duration: seconds, curve: 'linear', intensity: 0.5, relative: false, level: gainToDb(gain), stopWhenDone })
  }

  fade(spec: FadeSpec) {
    if (this.finished) return
    this.manualFade = true
    if (spec.level !== undefined) {
      const db = spec.relative ? Math.min(12, this.levelDb + spec.level) : spec.level
      this.rampLevel(dbToGain(db), spec.duration, spec.curve, spec.intensity)
    }
    if (spec.pan !== undefined) {
      const to = Math.max(-1, Math.min(1, spec.relative ? this.panner.pan.value + spec.pan : spec.pan))
      rampParam(this.panner.pan, this.ctx, valueCurve(this.panner.pan.value, to, spec.curve, spec.intensity), spec.duration)
    }
    if (spec.stopWhenDone) {
      if (this.stopTimeout) clearTimeout(this.stopTimeout)
      this.stopTimeout = setTimeout(() => this.finish(), spec.duration * 1000 + 30)
    }
  }

  duck(gain: number, seconds: number) {
    const now = this.ctx.currentTime
    const g = this.duckNode.gain
    g.cancelScheduledValues(now)
    g.setValueAtTime(g.value, now)
    g.linearRampToValueAtTime(gain, now + Math.max(0.01, seconds))
  }

  private stopAllNodes() {
    for (const s of this.queue) {
      try {
        s.node.stop()
        s.node.disconnect()
      } catch {
        /* not started */
      }
    }
    this.queue = []
  }

  private resumeAt: { pass: Pass; planAfter: SegmentPlan; filePos: number; before: number } | null = null

  pause() {
    if (this.finished || this._paused) return
    const now = this.ctx.currentTime
    this.pausedAt = this.elapsed
    const cur = this.queue.find((q) => now >= q.when && now < q.endWhen) ?? this.queue[0]
    this.resumeAt = cur
      ? { pass: cur.pass, planAfter: cur.planAfter.clone(), filePos: Math.min(cur.pass.end - 0.01, cur.from + Math.max(0, now - cur.when) * this.rate), before: cur.before }
      : null
    this.stopAllNodes()
    this.endWhen = 0
    this._paused = true
  }

  resume() {
    if (this.finished || !this._paused) return
    this._paused = false
    const r = this.resumeAt
    if (!r) return this.finish()
    this.plan = r.planAfter
    this.schedule(r.pass, r.filePos, this.ctx.currentTime + 0.02, r.before)
    this.fillAhead()
  }

  seek(time: number) {
    if (this.finished) return
    this.stopAllNodes()
    this.endWhen = 0
    const fileTime = Math.min(this.fileEnd - 0.05, this.opts.startAt + Math.max(0, time) * this.rate)
    const p = this.plan.restartAt(fileTime)
    if (!p) return this.finish()
    if (this._paused) {
      this.resumeAt = { pass: p, planAfter: this.plan.clone(), filePos: fileTime, before: 0 }
      this.pausedAt = time
      return
    }
    this.schedule(p, fileTime, this.ctx.currentTime + 0.02, 0)
    if (this.endFading && !this.manualFade) {
      this.endFading = false
      this.rampLevel(dbToGain(this.opts.volumeDb), 0.05, 'linear')
    }
    this.fillAhead()
  }

  stop(fade: number) {
    if (this.finished) return
    if (fade <= 0) return this.finish()
    this.fade({ duration: fade, curve: 'scurve', intensity: 0.5, relative: false, level: -60, stopWhenDone: true })
  }

  private finish() {
    if (this.finished) return
    this.finished = true
    if (this.stopTimeout) clearTimeout(this.stopTimeout)
    this.stopAllNodes()
    try {
      this.level.disconnect()
      this.duckNode.disconnect()
      this.trimNode.disconnect()
      this.panner.disconnect()
    } catch {
      /* ignore */
    }
    this.onEnded?.()
  }
}
