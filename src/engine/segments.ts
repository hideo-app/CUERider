/**
 * Play order of a media cue with slices and loops (QLab "Time & Loops").
 * The file range [start, end] is split by slice markers; each slice has a play count
 * (0 = skip, -1 = infinite, n), and the whole cue has a play count too.
 * `next()` returns the next pass to play; Devamp changes the remaining plan.
 */

export interface Segment {
  start: number
  end: number
  /** 0 skip · -1 infinite · n times */
  count: number
}

export interface Pass {
  index: number
  start: number
  end: number
}

/** a cue's range and loops, as the engines plan them (see src-tauri/src/audio/plan.rs) */
export interface PlanSpec {
  startAt: number
  endAt: number
  slices: { time: number; playCount: number }[]
  firstSlicePlayCount: number
  playCount: number
}

export function planOf(o: { startAt: number; endAt: number; slices?: { time: number; playCount: number }[]; firstSlicePlayCount?: number; playCount: number }): PlanSpec {
  // slices in time order: the engines cut the range at them in that order (while a marker is
  // dragged past another, the cue's own list is not sorted yet)
  const slices = (o.slices ?? []).map((s) => ({ time: s.time, playCount: s.playCount })).sort((a, b) => a.time - b.time)
  return { startAt: o.startAt, endAt: o.endAt, slices, firstSlicePlayCount: o.firstSlicePlayCount ?? 1, playCount: o.playCount }
}

export function buildSegments(startAt: number, end: number, slices: { time: number; playCount: number }[], firstCount: number): Segment[] {
  const marks = slices.map((s) => s.time).filter((t) => t > startAt + 0.01 && t < end - 0.01)
  const counts = slices.filter((s) => s.time > startAt + 0.01 && s.time < end - 0.01).map((s) => s.playCount)
  const bounds = [startAt, ...marks, end]
  const segs: Segment[] = []
  for (let i = 0; i < bounds.length - 1; i++) segs.push({ start: bounds[i], end: bounds[i + 1], count: i === 0 ? firstCount : counts[i - 1] })
  return segs
}

export class SegmentPlan {
  private segs: Segment[]
  /** -1 infinite, n remaining whole-cue passes */
  private cueLeft: number
  private segIdx = -1
  private left = 0
  private noLoops = false
  /** the segment whose pass playing now was devamped ('slice'): its loop ends with this pass (-1 none) */
  private devamped = -1
  /** completed audio time (seconds of file) */
  private doneTime = 0
  private current: Pass | null = null

  constructor(segs: Segment[], cuePlayCount: number) {
    this.segs = segs
    this.cueLeft = cuePlayCount === 0 ? -1 : Math.max(1, cuePlayCount)
  }

  private countOf(i: number) {
    const c = this.segs[i].count
    if (this.noLoops) return c === 0 ? 0 : 1
    return c
  }

  get pass(): Pass | null {
    return this.current
  }

  /** advance to the next pass, or null at the end */
  next(): Pass | null {
    if (this.current) this.doneTime += this.current.end - this.current.start
    // the devamped pass is over: what follows plays as planned
    this.devamped = -1
    if (this.segIdx >= 0 && (this.left === -1 || this.left > 1)) {
      if (this.left > 0) this.left--
      return (this.current = this.make(this.segIdx))
    }
    let i = this.segIdx + 1
    for (let guard = 0; guard < 2; ) {
      while (i < this.segs.length && this.countOf(i) === 0) i++
      if (i < this.segs.length) {
        this.segIdx = i
        this.left = this.countOf(i)
        return (this.current = this.make(i))
      }
      if (this.cueLeft === -1 || this.cueLeft > 1) {
        if (this.cueLeft > 0) this.cueLeft--
        i = 0
        guard++ // a cue whose slices are all skipped must not spin forever
        continue
      }
      break
    }
    return (this.current = null)
  }

  private make(index: number): Pass {
    return { index, start: this.segs[index].start, end: this.segs[index].end }
  }

  /** leave the current loop: 'slice' = finish this slice, 'cue' = ignore all loops from now on */
  devamp(mode: 'slice' | 'cue') {
    if (mode === 'cue') this.noLoops = true
    this.left = 1
    if (this.segIdx >= 0) this.devamped = this.segIdx
    // a single-slice cue loops as a whole: devamp means "stop looping"
    if (mode === 'cue' || this.segs.length === 1) this.cueLeft = 1
  }

  /**
   * a devamp taken under `old` (the plan that played, with its state) kept by this new plan,
   * already restarted where it carries on (plan.rs `carry_devamp`): a whole-cue devamp stays; a
   * slice devamp holds while it carries on in that same segment (this pass is its last)
   */
  carryDevamp(old: SegmentPlan) {
    if (old.noLoops) return this.devamp('cue')
    if (old.devamped < 0) return
    if (this.segIdx >= 0 && this.segIdx === this.sameSegment(old, old.devamped)) this.devamp('slice')
    // a single-slice cue had stopped looping as a whole
    if (old.segs.length === 1) this.cueLeft = 1
  }

  /** true if the plan contains an infinite loop that has not been devamped */
  get infinite(): boolean {
    if (this.noLoops) return false
    if (this.cueLeft === -1) return true
    if (this.left === -1) return true
    return this.segs.slice(this.segIdx + 1).some((s) => s.count === -1)
  }

  /** total play time in file seconds (0 if infinite) */
  totalTime(): number {
    if (this.infinite) return 0
    let t = this.doneTime
    if (this.current) t += (this.current.end - this.current.start) * Math.max(1, this.left)
    // remaining segments of this cue pass
    for (let i = this.segIdx + 1; i < this.segs.length; i++) t += (this.segs[i].end - this.segs[i].start) * Math.max(0, this.countOf(i))
    // remaining whole-cue passes
    if (this.cueLeft > 1) {
      const once = this.segs.reduce((a, s, i) => a + (s.end - s.start) * Math.max(0, this.countOf(i)), 0)
      t += once * (this.cueLeft - 1)
    }
    return t
  }

  /** played file seconds given the position inside the current pass */
  elapsed(position: number): number {
    if (!this.current) return this.doneTime
    return this.doneTime + Math.max(0, Math.min(position, this.current.end) - this.current.start)
  }

  /** is the current pass the last one? (for the end-of-cue fade-out) */
  get lastPass(): boolean {
    if (this.infinite) return false
    if (this.left > 1) return false
    for (let i = this.segIdx + 1; i < this.segs.length; i++) if (this.countOf(i) !== 0) return false
    return this.cueLeft <= 1
  }

  clone(): SegmentPlan {
    const c = new SegmentPlan(this.segs, 1)
    Object.assign(c, { cueLeft: this.cueLeft, segIdx: this.segIdx, left: this.left, noLoops: this.noLoops, devamped: this.devamped, doneTime: this.doneTime, current: this.current })
    return c
  }

  /**
   * where to carry on after the cue's range or loops were edited while it played (the twin of
   * plan.rs `resume_point`; `this` is the new plan, `old` the one it played, `index` its segment
   * there): the same segment, at `time` when still inside it; past its new end a loop starts
   * over and anything else goes on to what follows (a loop left by a devamp too); before its
   * start, from it
   */
  resumePoint(old: SegmentPlan, index: number, time: number): number {
    const s = this.segs[this.sameSegment(old, index)]
    if (!s) return time
    if (time < s.start) return s.start
    if (time < s.end) return time
    const looping = s.count !== 1 && s.count !== 0 && !this.noLoops && !old.noLoops && old.devamped !== index
    return looping ? s.start : s.end
  }

  /**
   * `old`'s segment `index` in this plan (plan.rs `same_segment`): the one starting where it
   * started (a slice added or removed before it shifts every index); else, as many segments as
   * before (its start moved), the same index; else the one that now holds its old start
   */
  private sameSegment(old: SegmentPlan, index: number): number {
    const last = Math.max(0, this.segs.length - 1)
    const from = old.segs[index]?.start
    if (from === undefined) return Math.min(index, last)
    const same = this.segs.findIndex((s) => Math.abs(s.start - from) < 1e-6)
    if (same >= 0) return same
    if (this.segs.length === old.segs.length) return Math.min(index, last)
    const holds = this.segs.findIndex((s) => from >= s.start && from < s.end)
    if (holds >= 0) return holds
    return this.segs.length && from < this.segs[0].start ? 0 : last
  }

  /** restart from a file position (seek): counts reset, position mapped to its segment */
  restartAt(time: number): Pass | null {
    this.doneTime = 0
    this.current = null
    this.devamped = -1
    let idx = this.segs.findIndex((s) => time >= s.start && time < s.end)
    if (idx < 0) idx = this.segs.length - 1
    this.segIdx = idx
    this.left = this.countOf(idx) === 0 ? 1 : this.countOf(idx)
    this.current = this.make(idx)
    return this.current
  }
}
