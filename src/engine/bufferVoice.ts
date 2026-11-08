/**
 * Sample-accurate playback for cues with loops / slices (beds, vamps).
 * The file is decoded to an AudioBuffer and every pass of the SegmentPlan is scheduled
 * back-to-back on the audio clock, so loops have no gap. Rate changes pitch here
 * ("preserve pitch" needs the media-element engine).
 */
import type { FxSlot } from '../types'
import { riddenLevel, type FadeSpec, type Handle } from './handle'
import { dbToGain } from '../utils/format'
import { envelopeDb } from '../model/envelope'
import { t } from '../i18n'
import { SegmentPlan, buildSegments, planOf, type Pass, type PlanSpec } from './segments'
import { VoiceChain } from './voiceChain'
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

/** decode a file ahead of time (standby cue), so starting it does not wait for the decode */
export function preloadBuffer(ctx: BaseAudioContext, url: string): void {
  void loadBuffer(ctx, url).catch(() => {})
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
  private chain: VoiceChain
  private finished = false
  private _paused = false
  private pausedAt = 0
  private endWhen = 0
  private endFading = false
  private manualFade = false
  private devampCb: (() => void) | null = null
  private devampAt = Infinity
  private rate: number
  onEnded?: () => void
  onError?: (msg: string) => void

  constructor(ctx: AudioContext, destination: AudioNode, opts: VoiceOptions) {
    this.ctx = ctx
    this.opts = opts
    this.rate = opts.rate && opts.rate > 0 ? opts.rate : 1
    this.chain = new VoiceChain(ctx, destination, opts)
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
    return this.chain.levelDb
  }

  async start(): Promise<void> {
    if (this.ctx.state === 'suspended') await this.ctx.resume()
    this.buffer = await loadBuffer(this.ctx, this.opts.url)
    this.plan = new SegmentPlan(buildSegments(this.opts.startAt, this.fileEnd, this.opts.slices ?? [], this.opts.firstSlicePlayCount ?? 1), this.opts.playCount)
    const now = this.ctx.currentTime + 0.03
    const g = this.chain.level.gain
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
    node.connect(this.chain.input)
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

  /** `from`: the level the fade starts at (default: the present one), not before `after` */
  private armEndFade(from?: number, after = 0) {
    const fo = this.opts.fadeOut
    if (fo <= 0 || this.manualFade || this.endFading) return
    this.endFading = true
    const at = Math.max(this.ctx.currentTime, after, this.endWhen - fo)
    const g = this.chain.level.gain
    g.cancelScheduledValues(at)
    g.setValueAtTime(from ?? g.value, at)
    g.linearRampToValueAtTime(0, this.endWhen)
  }

  tick() {
    if (this.finished || this._paused) return
    const now = this.ctx.currentTime
    if (this.opts.envelope?.length) this.chain.setEnvelope(envelopeDb(this.opts.envelope, this.elapsed))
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
    // paused: the plan goes on from the pass it was paused in
    if (this._paused && this.resumeAt) this.plan = this.resumeAt.planAfter
    this.plan.devamp(mode)
    // the pass playing keeps it (pause, replan restore from there)
    if (cur) cur.planAfter = this.plan.clone()
    this.devampCb = onSliceEnd ?? null
    this.devampAt = cur ? cur.endWhen : this.ctx.currentTime
    this.fillAhead()
  }

  setEffects(list: FxSlot[] | undefined) {
    this.chain.setEffects(list)
  }

  fxGr(): number[] {
    return this.chain.fxGr()
  }

  fade(spec: FadeSpec) {
    if (this.finished) return
    if (spec.ride) {
      // the voice's own level from now on (a seek or an edit goes back to it, as MediaVoice)
      const ridden = riddenLevel(this.opts.volumeDb, spec)
      if (ridden !== undefined) this.opts.volumeDb = ridden
      // the end fade stays: once in it a ridden level is left out; before it (planned ahead
      // here, MediaVoice starts it when it comes) it is planned again from the new level
      const inEnd = this.endFading && this.ctx.currentTime >= this.endWhen - this.opts.fadeOut
      this.chain.fadeLevelPan(inEnd ? { ...spec, level: undefined } : spec)
      if (this.endFading && !inEnd && ridden !== undefined) {
        this.endFading = false
        this.armEndFade(dbToGain(ridden), this.ctx.currentTime + spec.duration)
      }
      return
    }
    this.manualFade = true
    this.chain.fadeLevelPan(spec)
    if (spec.stopWhenDone) this.chain.scheduleFinish(spec.duration, () => this.finish())
  }

  duck(gain: number, seconds: number) {
    this.chain.duck(gain, seconds)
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
      this.chain.rampLevel(dbToGain(this.opts.volumeDb), 0.05, 'linear')
    }
    this.fillAhead()
  }

  /**
   * the cue's range or loops were edited while it plays: from where it is, under the new plan
   * (as the native engine and MediaVoice), the play time going on
   */
  replan(p: PlanSpec) {
    if (this.finished || !this.buffer) return
    const now = this.ctx.currentTime
    const cur = this.queue.find((s) => now >= s.when && now < s.endWhen) ?? this.queue[0]
    const at = this._paused
      ? this.resumeAt
      : cur
        ? { pass: cur.pass, planAfter: cur.planAfter, filePos: Math.min(cur.pass.end, cur.from + Math.max(0, now - cur.when) * this.rate) }
        : null
    if (!at) return
    const elapsed = this.elapsed
    // the plan as it stands in the pass heard (with a devamp taken)
    const old = at.planAfter
    Object.assign(this.opts, planOf(p))
    this.plan = new SegmentPlan(buildSegments(this.opts.startAt, this.fileEnd, this.opts.slices ?? [], this.opts.firstSlicePlayCount ?? 1), this.opts.playCount)
    const time = this.plan.resumePoint(old, at.pass.index, at.filePos)
    const pass = this.plan.restartAt(time)
    if (!pass) return this.finish()
    // a devamp taken holds under the new plan
    this.plan.carryDevamp(old)
    // the play time before this pass, so that `elapsed` goes on from where it is
    const before = elapsed * this.rate - (time - pass.start)
    if (this._paused) {
      this.resumeAt = { pass, planAfter: this.plan.clone(), filePos: time, before }
      return
    }
    this.stopAllNodes()
    this.endWhen = 0
    this.schedule(pass, time, now + 0.02, before)
    // a devamp waiting for its slice end: the end of this pass
    if (this.devampCb) this.devampAt = this.queue[0].endWhen
    if (this.endFading && !this.manualFade) {
      // the end may have moved: the end fade is armed again from the new one
      this.endFading = false
      this.chain.rampLevel(dbToGain(this.opts.volumeDb), 0.05, 'linear')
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
    this.chain.clearFinish()
    this.stopAllNodes()
    try {
      this.chain.disconnect()
    } catch {
      /* ignore */
    }
    this.onEnded?.()
  }
}
