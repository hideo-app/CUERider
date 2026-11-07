import { describe, expect, it } from 'vitest'
import { elapsedNow, parentsFirst, readLiveState, restartOffset, writeLiveState, type SavedInstance } from './liveState'

const inst = (iid: string, parentIid: string | null, extra: Partial<SavedInstance> = {}): SavedInstance => ({
  iid,
  cueId: 'c' + iid,
  parentIid,
  kind: 'native',
  preview: false,
  paused: false,
  elapsed: 10,
  postWaitLeft: null,
  ...extra,
})

describe('live state across a reload', () => {
  it('counts the time the page was away for running cues only', () => {
    expect(elapsedNow(inst('a', null), 1000, 3500)).toBe(12.5)
    expect(elapsedNow(inst('a', null, { paused: true }), 1000, 3500)).toBe(10)
  })

  it('puts parents before their children', () => {
    const order = parentsFirst([inst('kid', 'mid'), inst('mid', 'top'), inst('top', null), inst('solo', null)])
    expect(order.map((i) => i.iid).indexOf('top')).toBeLessThan(order.map((i) => i.iid).indexOf('mid'))
    expect(order.map((i) => i.iid).indexOf('mid')).toBeLessThan(order.map((i) => i.iid).indexOf('kid'))
  })

  it('starts a lost Web Audio cue inside the pass it was in', () => {
    expect(restartOffset(25, 1, 10)).toBe(5)
    expect(restartOffset(5, 2, 0)).toBe(10)
  })

  it('round-trips through session storage and forgets an empty state', () => {
    const s = { v: 1 as const, savedAt: 1, pausedAll: false, armOverride: {}, targetOverride: {}, instances: [inst('a', null)] }
    const store = new Map<string, string>()
    const g = globalThis as unknown as { sessionStorage: Storage }
    const prev = g.sessionStorage
    g.sessionStorage = {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    } as Storage
    try {
      writeLiveState(s)
      expect(readLiveState()?.instances[0].iid).toBe('a')
      writeLiveState({ ...s, instances: [] })
      expect(readLiveState()).toBeNull()
    } finally {
      g.sessionStorage = prev
    }
  })
})
