import { describe, expect, it } from 'vitest'
import { cloneEffects, eqResponse, fixEffects, fxValue, newFxSlot } from './effects'
import { migrateShow } from './migrate'
import { pasteProperties } from './clipboard'
import { createCue } from './factory'
import type { AudioCue } from '../types'

const nm = (t: string) => t
const names = { cueName: nm, list: 'Main', cart: 'Cart' }

describe('effects', () => {
  it('draws the EQ as the engine runs it', () => {
    const eq = newFxSlot('eq')
    expect(eqResponse(eq, [1000])[0]).toBeCloseTo(0, 5)
    eq.params.p2On = 1
    eq.params.p2Gain = 6
    expect(eqResponse(eq, [1000])[0]).toBeCloseTo(6, 1)
    eq.params.hpOn = 1
    eq.params.hpFreq = 200
    expect(eqResponse(eq, [50])[0]).toBeLessThan(-20)
    eq.params.gain = -3
    expect(eqResponse(eq, [1000])[0]).toBeCloseTo(3, 1)
  })

  it('reads defaults for values not set', () => {
    const c = newFxSlot('comp')
    expect(fxValue(c, 'threshold')).toBe(-20)
    c.params.threshold = -30
    expect(fxValue(c, 'threshold')).toBe(-30)
  })

  it('cleans chains from a file', () => {
    const fx = fixEffects([
      { id: 'a', kind: 'limiter', params: { ceiling: -2, bad: 'x' }, bypass: true },
      { kind: 'nope' },
      { id: 'c', kind: 'clap', params: { '12': 0.5 } },
      { id: 'd', kind: 'clap', clap: { path: 'C:/x.clap', pluginId: 'org.x', name: 'X', state: 'AAA=' } },
    ])
    expect(fx).toEqual([
      { id: 'a', kind: 'limiter', bypass: true, params: { ceiling: -2 } },
      { id: 'd', kind: 'clap', bypass: false, params: {}, clap: { path: 'C:/x.clap', pluginId: 'org.x', name: 'X', state: 'AAA=' } },
    ])
    expect(fixEffects('x')).toBeUndefined()
    const copy = cloneEffects(fx)
    expect(copy[0].id).not.toBe('a')
    expect(copy[1].clap?.state).toBe('AAA=')
  })

  it('keeps effects of cues, buses and inputs through a migration', () => {
    const cue = { ...createCue('audio', '1', nm), effects: [{ id: 'e', kind: 'eq', bypass: false, params: { gain: 2 } }] }
    const show = migrateShow({
      app: 'CueRider',
      version: 3,
      name: 'x',
      lists: [{ id: 'l', name: 'L', kind: 'list', cues: [cue, createCue('audio', '2', nm)] }],
      settings: {
        buses: { queue: { patchId: '', volume: 0, name: '', enabled: true, effects: [{ id: 'l', kind: 'limiter', params: {} }] } },
        inputs: [{ id: 'in1', name: '', device: '', channels: [0], effects: [{ id: 'g', kind: 'gate', params: {} }] }],
      },
    }, names)
    const [a, b] = show.lists[0].cues as AudioCue[]
    expect(a.effects?.[0].params.gain).toBe(2)
    expect(b.effects).toBeUndefined()
    expect(show.settings.buses.queue.effects?.[0].kind).toBe('limiter')
    expect(show.settings.inputs[0].effects?.[0].kind).toBe('gate')
  })

  it('pastes a chain onto a cue that has none', () => {
    const a = createCue('audio', '1', nm) as AudioCue
    const b = createCue('audio', '2', nm) as AudioCue
    a.effects = [newFxSlot('delay')]
    expect(pasteProperties(a, b, ['effects'])).toBe(1)
    expect(b.effects?.[0].kind).toBe('delay')
    b.effects![0].params.time = 100
    expect(a.effects[0].params.time).toBeUndefined()
  })
})

describe('effect presets', () => {
  it('factory presets use known parameters', async () => {
    const { FACTORY_PRESETS, FX_PARAMS } = await import('./effects')
    for (const [kind, list] of Object.entries(FACTORY_PRESETS)) {
      const keys = FX_PARAMS[kind as keyof typeof FX_PARAMS].map((d) => d.key)
      for (const p of list) for (const k of Object.keys(p.params)) expect(keys, `${kind} ${p.name} ${k}`).toContain(k)
    }
  })
})
