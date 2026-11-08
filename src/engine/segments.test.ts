import { describe, expect, it } from 'vitest'
import { buildSegments, SegmentPlan } from './segments'

const run = (plan: SegmentPlan, max = 20) => {
  const out: number[] = []
  for (let p = plan.next(); p && out.length < max; p = plan.next()) out.push(p.index)
  return out
}

describe('SegmentPlan', () => {
  it('plays a plain cue once, or n times', () => {
    expect(run(new SegmentPlan(buildSegments(0, 10, [], 1), 1))).toEqual([0])
    expect(run(new SegmentPlan(buildSegments(0, 10, [], 1), 3))).toEqual([0, 0, 0])
  })

  it('loops slices by their play counts and skips zero', () => {
    const segs = buildSegments(0, 30, [{ time: 10, playCount: 3 }, { time: 20, playCount: 0 }], 1)
    expect(segs.map((s) => [s.start, s.end, s.count])).toEqual([
      [0, 10, 1],
      [10, 20, 3],
      [20, 30, 0],
    ])
    expect(run(new SegmentPlan(segs, 1))).toEqual([0, 1, 1, 1])
  })

  it('devamp leaves an infinite slice and continues', () => {
    const plan = new SegmentPlan(buildSegments(0, 30, [{ time: 10, playCount: -1 }, { time: 20, playCount: 1 }], 1), 1)
    expect(plan.next()?.index).toBe(0)
    expect(plan.next()?.index).toBe(1)
    expect(plan.next()?.index).toBe(1)
    expect(plan.infinite).toBe(true)
    plan.devamp('slice')
    expect(plan.next()?.index).toBe(2)
    expect(plan.next()).toBeNull()
  })

  it('devamp on an infinitely looping cue plays to the end once', () => {
    const plan = new SegmentPlan(buildSegments(0, 10, [], 1), 0)
    plan.next()
    expect(plan.next()?.index).toBe(0)
    plan.devamp('slice')
    expect(plan.next()).toBeNull()
  })

  it('devamp cue ignores every loop', () => {
    const plan = new SegmentPlan(buildSegments(0, 30, [{ time: 10, playCount: -1 }, { time: 20, playCount: 5 }], 1), 1)
    plan.next()
    plan.next()
    plan.devamp('cue')
    expect(run(plan)).toEqual([2])
  })

  it('computes total time and the last pass', () => {
    const plan = new SegmentPlan(buildSegments(0, 30, [{ time: 10, playCount: 2 }], 1), 1)
    plan.next()
    expect(plan.totalTime()).toBe(10 + 20 * 2)
    expect(plan.lastPass).toBe(false)
    plan.next()
    plan.next()
    expect(plan.lastPass).toBe(true)
    expect(plan.elapsed(25)).toBe(10 + 20 + 15)
  })

  it('does not spin when every slice is skipped', () => {
    const plan = new SegmentPlan(buildSegments(0, 20, [{ time: 10, playCount: 0 }], 0), 0)
    expect(run(plan)).toEqual([])
  })

  it('carries an edited loop on from the right place (as plan.rs)', () => {
    const spec = (slices: { time: number; playCount: number }[], startAt = 0) => new SegmentPlan(buildSegments(startAt, 30, slices, 1), 1)
    // a loop on 10..20 shortened to 10..15
    const old = spec([{ time: 10, playCount: -1 }, { time: 20, playCount: 1 }])
    const plan = spec([{ time: 10, playCount: -1 }, { time: 15, playCount: 1 }])
    expect(plan.resumePoint(old, 1, 12)).toBe(12)
    expect(plan.resumePoint(old, 1, 17)).toBe(10)
    // a loop put on 10..15 while the first pass played at 12
    expect(plan.resumePoint(spec([]), 0, 12)).toBe(10)
    // the start of the last part moved from 12 to 15 while it played at 13
    expect(plan.resumePoint(spec([{ time: 10, playCount: -1 }, { time: 12, playCount: 1 }]), 2, 13)).toBe(15)
  })

  it('an edit before the segment playing does not move it (as plan.rs)', () => {
    const spec = (slices: number[], startAt = 0) => new SegmentPlan(buildSegments(startAt, 30, slices.map((time) => ({ time, playCount: 1 })), 1), 1)
    const old = spec([10, 20])
    expect(spec([5, 10, 20]).resumePoint(old, 1, 12)).toBe(12)
    expect(spec([20]).resumePoint(old, 2, 25)).toBe(25)
    expect(spec([20]).resumePoint(old, 1, 12)).toBe(12)
    expect(spec([10, 20], 15).resumePoint(old, 1, 12)).toBe(15)
  })

  it('an edit keeps a devamp (as plan.rs)', () => {
    const spec = (end: number, slices: [number, number][], count = 1) =>
      new SegmentPlan(buildSegments(0, end, slices.map(([time, playCount]) => ({ time, playCount })), 1), count)
    const loops: [number, number][] = [
      [10, -1],
      [20, 1],
    ]
    // a slice devamp in the endless 10..20, then the end moved from 30 to 28 while it plays at 15
    const old = spec(30, loops)
    old.next()
    old.next()
    old.devamp('slice')
    let plan = spec(28, loops)
    plan.restartAt(plan.resumePoint(old, 1, 15))
    plan.carryDevamp(old)
    expect(plan.infinite).toBe(false)
    expect(run(plan)).toEqual([2])
    // past the new end of the devamped loop: on to what follows, not back to its start
    expect(
      spec(30, [
        [10, -1],
        [14, 1],
      ]).resumePoint(old, 1, 15),
    ).toBe(14)
    // the devamped pass over (now in 20..30): the devamp is spent, a loop goes on looping
    old.next()
    plan = spec(30, [
      [10, -1],
      [20, 2],
    ])
    plan.restartAt(25)
    plan.carryDevamp(old)
    expect(run(plan)).toEqual([2])
  })

  it('an edit keeps a whole-cue devamp (as plan.rs)', () => {
    const spec = (end: number, slices: [number, number][]) =>
      new SegmentPlan(buildSegments(0, end, slices.map(([time, playCount]) => ({ time, playCount })), 1), 0)
    const old = spec(30, [
      [10, -1],
      [20, 3],
    ])
    old.next()
    old.next()
    old.devamp('cue')
    // a third loop added while it plays at 15 (still the devamped 10..20)
    let plan = spec(30, [
      [10, -1],
      [20, 3],
      [25, -1],
    ])
    plan.restartAt(plan.resumePoint(old, 1, 15))
    plan.carryDevamp(old)
    expect(plan.infinite).toBe(false)
    expect(run(plan)).toEqual([2, 3])
    // a single-slice cue left by a slice devamp stops looping as a whole
    const one = spec(30, [])
    one.next()
    one.devamp('slice')
    plan = spec(28, [])
    plan.restartAt(5)
    plan.carryDevamp(one)
    expect(run(plan)).toEqual([])
  })

  it('a clone keeps a devamp', () => {
    const plan = new SegmentPlan(buildSegments(0, 30, [{ time: 10, playCount: -1 }], 1), 1)
    plan.next()
    plan.next()
    plan.devamp('slice')
    const next = new SegmentPlan(buildSegments(0, 30, [{ time: 10, playCount: -1 }], 1), 1)
    next.restartAt(15)
    next.carryDevamp(plan.clone())
    expect(next.infinite).toBe(false)
  })
})
