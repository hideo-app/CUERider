import { describe, expect, it } from 'vitest'
import { migrateShow } from './migrate'
import { AUTO_TARGET, resolveVideoTarget } from '../types'

const names = { cueName: (t: string) => t, list: 'Main', cart: 'Cart' }

describe("a list's default video output", () => {
  it('is kept when the output exists, dropped when it is gone', () => {
    const show = migrateShow({ app: 'CueRider', version: 2, name: 'x', lists: [{ id: 'l', name: 'L', kind: 'list', cues: [] }, { id: 'm', name: 'M', kind: 'list', cues: [], videoTarget: 'gone' }], settings: {} }, names)
    expect(show.lists[1].videoTarget).toBeUndefined()
    const out = show.settings.webOutputs[0]?.id ?? show.settings.windowOutputs[0].id
    const again = migrateShow({ ...JSON.parse(JSON.stringify(show)), lists: [{ ...show.lists[0], videoTarget: out }] }, names)
    expect(again.lists[0].videoTarget).toBe(out)
  })

  it('"Automatic" plays on the list output, else the show one, and survives loading', () => {
    const show = migrateShow({ app: 'CueRider', version: 2, name: 'x', lists: [{ id: 'l', name: 'L', kind: 'list', cues: [{ id: 'v', type: 'video', number: '1', name: 'v', target: 'auto' }] }], settings: {} }, names)
    const s = show.settings
    const v = show.lists[0].cues[0] as { target: string }
    expect(v.target).toBe(AUTO_TARGET)
    const other = s.windowOutputs[0].id
    expect(resolveVideoTarget(AUTO_TARGET, show.lists[0], s)).toBe(s.videoTarget)
    expect(resolveVideoTarget(AUTO_TARGET, { videoTarget: other }, s)).toBe(other)
    // a list default that no longer exists: the show's
    expect(resolveVideoTarget(AUTO_TARGET, { videoTarget: 'gone' }, s)).toBe(s.videoTarget)
    // an explicit output stays itself
    expect(resolveVideoTarget(other, { videoTarget: 'x' }, s)).toBe(other)
  })
})
