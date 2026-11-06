import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { Runtime, type RuntimeDeps } from './runtime'
import { TimerHandle, type Handle } from '../handle'
import type { Cue, CueList, CueType, GroupCue } from '../../types'
import { createCue, createList, defaultSettings } from '../../model/factory'
import { findCue, listOf } from '../../model/tree'

/** media handle that "plays" for a given time */
class FakeMedia extends TimerHandle {
  fades: number[] = []
  ducks: number[] = []
  duck(gain: number) {
    this.ducks.push(Math.round(gain * 100) / 100)
  }
  devamped = false
  override stop(fade = 0) {
    this.fades.push(fade)
    super.stop()
  }
  devamp(_m: 'slice' | 'cue', onEnd?: () => void) {
    this.devamped = true
    onEnd?.()
  }
}

function audio(name: string, seconds: number, extra: Partial<Cue> = {}): Cue {
  const c = createCue('audio', name, () => name)
  Object.assign(c, { fileDuration: seconds, file: 'x', ...extra })
  return c
}
function make(type: CueType, name: string, extra: Record<string, unknown> = {}): Cue {
  return Object.assign(createCue(type, name, () => name), extra) as Cue
}

let lists: CueList[]
let started: string[]
let handles: Map<string, FakeMedia>
let played: string[]
/** cue name → started as a preview */
let previews: Record<string, boolean>
/** as-run events: "+A" on air, "-A" ended, "-A!" stopped */
let onAir: string[]
/** MIDI cue sends: "on:name" / "off:name" */
let midiSent: string[]
let rt: Runtime
let currentSettings: ReturnType<typeof defaultSettings>
const settings = () => currentSettings

function setup(cues: Cue[], cart: Cue[] = []) {
  const l = createList('list', 'main')
  l.cues = cues
  const c = createList('cart', 'cart')
  c.cues = cart
  lists = [l, c]
  started = []
  played = []
  previews = {}
  onAir = []
  midiSent = []
  handles = new Map()
  currentSettings = { ...defaultSettings(), transition: 'overlap' }
  const settings = currentSettings
  const deps: RuntimeDeps = {
    findCue: (id) => lists.map((x) => findCue(x.cues, id)).find(Boolean) ?? null,
    listOf: (id) => listOf(lists, id),
    isArmed: (c) => c.armed,
    targetOf: (c) => ('targetId' in c ? c.targetId : ''),
    settings: () => settings,
    sendMidi: (cue, phase) => midiSent.push(`${phase}:${cue.name}`),
    onAir: (inst) => onAir.push('+' + inst.name),
    offAir: (inst, stopped) => onAir.push('-' + inst.name + (stopped ? '!' : '')),
    createHandle: (cue, iid, opts) => {
      started.push(cue.name)
      previews[cue.name] = opts.preview
      const h = new FakeMedia('fileDuration' in cue ? cue.fileDuration : 1)
      handles.set(iid, h)
      return h as unknown as Handle
    },
    setArm: (id, armed) => {
      const c = deps.findCue(id)
      if (c) c.armed = armed
    },
    setTarget: () => {},
    setPlayhead: (list, id) => (list.playheadId = id),
    sendNetwork: (cue) => void started.push('net:' + cue.name),
    played: (cue) => void played.push(cue.name),
    notify: () => {},
    track: (o) => o,
    random: () => 0,
  }
  rt = new Runtime(deps)
  return l
}

const names = () => rt.instances.map((i) => i.name)
async function advance(ms: number) {
  await vi.advanceTimersByTimeAsync(ms)
}

beforeEach(() => vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance', 'queueMicrotask'] }))
afterEach(() => vi.useRealTimers())

describe('preview', () => {
  it('marks previews, also inside a previewed group, so they can play on the preview output', async () => {
    const l = setup([make('group', 'G', { mode: 'timeline', children: [audio('A', 2), audio('B', 2)] }), audio('C', 2)])
    rt.trigger(l.cues[0], 'preview')
    rt.trigger(l.cues[1], 'go')
    await advance(10)
    expect(previews).toEqual({ A: true, B: true, C: false })
  })
})

describe('MIDI cues', () => {
  it('send once, or hold and send the release on stop / after the duration', async () => {
    const l = setup([
      make('midi', 'M', { kind: 'pc' }),
      make('midi', 'H', { kind: 'noteOn', hold: true, duration: 0 }),
      make('midi', 'T', { kind: 'cc', hold: true, duration: 2 }),
      make('midi', 'N', { kind: 'pc', hold: true }),
    ])
    expect(rt.trigger(l.cues[0], 'go')).not.toBeNull()
    const h = rt.trigger(l.cues[1], 'go')!
    rt.trigger(l.cues[2], 'go')
    rt.trigger(l.cues[3], 'go')
    await advance(10)
    expect(midiSent).toEqual(['on:M', 'on:H', 'on:T', 'on:N'])
    // a held cue keeps running until stopped (panic included)
    expect(rt.instances.map((i) => i.name).sort()).toEqual(['H', 'T'])
    await advance(2100)
    expect(midiSent).toContain('off:T')
    rt.panic(0)
    await advance(10)
    expect(midiSent.filter((m) => m.startsWith('off'))).toEqual(['off:T', 'off:H'])
    expect(rt.instances).toEqual([])
    expect(h).toBeTruthy()
  })
})

describe('as-run hooks', () => {
  it('reports media going on air and leaving, but not previews or other cues', async () => {
    const l = setup([audio('A', 1, { continueMode: 'auto-continue' }), make('wait', 'W', { duration: 1 }), audio('B', 5), audio('P', 1)])
    rt.trigger(l.cues[0], 'go')
    rt.trigger(l.cues[3], 'preview')
    await advance(1100)
    expect(onAir).toEqual(['+A', '-A'])
    const b = rt.trigger(l.cues[2], 'go')!
    await advance(10)
    rt.stop(b.iid, 0)
    await advance(10)
    expect(onAir).toEqual(['+A', '-A', '+B', '-B!'])
  })
})

describe('timing', () => {
  it('pre-wait delays the action', async () => {
    const l = setup([audio('A', 2, { preWait: 1 })])
    rt.trigger(l.cues[0], 'go')
    expect(started).toEqual([])
    await advance(1000)
    expect(started).toEqual(['A'])
  })

  it('auto-continue fires the next cue after the post-wait', async () => {
    const l = setup([audio('A', 10, { continueMode: 'auto-continue', postWait: 3 }), audio('B', 5)])
    rt.trigger(l.cues[0], 'go')
    await advance(2900)
    expect(started).toEqual(['A'])
    await advance(200)
    expect(started).toEqual(['A', 'B'])
  })

  it('post-wait longer than the cue still fires the next one', async () => {
    const l = setup([audio('A', 1, { continueMode: 'auto-continue', postWait: 3 }), audio('B', 5)])
    rt.trigger(l.cues[0], 'go')
    await advance(3100)
    expect(started).toEqual(['A', 'B'])
  })

  it('auto-follow fires when the action ends, but not after a manual stop', async () => {
    const l = setup([audio('A', 2, { continueMode: 'auto-follow' }), audio('B', 5)])
    rt.trigger(l.cues[0], 'go')
    await advance(2100)
    expect(started).toEqual(['A', 'B'])

    const l2 = setup([audio('A', 2, { continueMode: 'auto-follow' }), audio('B', 5)])
    const i = rt.trigger(l2.cues[0], 'go')!
    rt.stop(i.iid, 0)
    await advance(3000)
    expect(started).toEqual(['A'])
  })

  it('disarmed cues skip their action but keep the chain; skip-if-disarmed removes them', async () => {
    const l = setup([audio('A', 1, { continueMode: 'auto-continue', armed: false }), audio('B', 1, { continueMode: 'auto-continue', armed: false, skipIfDisarmed: true }), audio('C', 1)])
    rt.trigger(l.cues[0], 'go')
    await advance(10)
    expect(started).toEqual(['C'])
  })

  it('panic cancels pending chains', async () => {
    const l = setup([audio('A', 1, { continueMode: 'auto-continue', postWait: 2 }), audio('B', 1)])
    rt.trigger(l.cues[0], 'go')
    await advance(1100)
    rt.panic(0)
    await advance(2000)
    expect(started).toEqual(['A'])
  })
})

describe('second trigger', () => {
  it('ignores a new start by default and resumes a paused cue', async () => {
    const l = setup([audio('A', 5)])
    const i = rt.trigger(l.cues[0])!
    expect(rt.trigger(l.cues[0])).toBeNull()
    rt.pause(i.iid)
    rt.trigger(l.cues[0])
    expect(i.state).toBe('running')
  })

  it('panic / restart / new instance', async () => {
    const a = audio('A', 5)
    const l = setup([a])
    a.triggers.secondTrigger = 'hardStopRestart'
    rt.trigger(a)
    rt.trigger(a)
    expect(started).toEqual(['A', 'A'])
    expect(rt.instances).toHaveLength(1)
    a.triggers.secondTrigger = 'newInstance'
    rt.trigger(a)
    expect(rt.instances.length).toBe(2)
    a.triggers.secondTrigger = 'panic'
    rt.trigger(a)
    expect(rt.instances.every((i) => i.state === 'stopping' || !rt.instances.includes(i))).toBe(true)
    void l
  })

  it('hold-to-play: release stops the cue', () => {
    const a = audio('A', 5)
    a.triggers.onRelease = true
    setup([a])
    rt.trigger(a)
    rt.release(a)
    expect(rt.instances).toHaveLength(0)
  })
})

describe('groups', () => {
  const group = (mode: GroupCue['mode'], children: Cue[], extra: Partial<GroupCue> = {}) => make('group', 'G', { mode, children, ...extra }) as GroupCue

  it('timeline starts all children and ends with the last', async () => {
    const g = group('timeline', [audio('A', 1), audio('B', 3, { preWait: 1 })])
    const l = setup([g])
    rt.trigger(l.cues[0], 'go')
    expect(started).toEqual(['A'])
    await advance(1000)
    expect(started).toEqual(['A', 'B'])
    expect(names()).toContain('G')
    await advance(3100)
    expect(rt.instances).toHaveLength(0)
    expect(played).toEqual(['G'])
  })

  it('start first plays only the first child unless chained', async () => {
    const g = group('startFirst', [audio('A', 1, { continueMode: 'auto-follow' }), audio('B', 1), audio('C', 1)])
    const l = setup([g])
    rt.trigger(l.cues[0], 'go')
    await advance(2500)
    expect(started).toEqual(['A', 'B'])
    expect(rt.instances).toHaveLength(0)
  })

  it('group stays alive during a child post-wait', async () => {
    const g = group('startFirst', [audio('A', 0.5, { continueMode: 'auto-continue', postWait: 2 }), audio('B', 1)])
    const l = setup([g])
    rt.trigger(l.cues[0], 'go')
    await advance(1000)
    expect(names()).toEqual(['G'])
    await advance(1100)
    expect(started).toEqual(['A', 'B'])
  })

  it('playlist plays children one after another and loops', async () => {
    const g = group('playlist', [audio('A', 1), audio('B', 1)], { loop: true })
    const l = setup([g])
    rt.trigger(l.cues[0], 'go')
    await advance(1050)
    await advance(1050)
    await advance(100)
    expect(started.slice(0, 3)).toEqual(['A', 'B', 'A'])
    rt.stop(rt.instances.find((i) => i.name === 'G')!.iid, 0)
    expect(rt.instances).toHaveLength(0)
  })

  it('playlist crossfade starts the next child before the end', async () => {
    const g = group('playlist', [audio('A', 3), audio('B', 3)], { crossfade: true, crossfadeTime: 1 })
    const l = setup([g])
    rt.trigger(l.cues[0], 'go')
    for (let t = 0; t < 2100; t += 50) {
      await advance(50)
      rt.tick()
    }
    expect(started).toEqual(['A', 'B'])
  })

  it('GO on a playlist crossfades what was playing, but not its own items', async () => {
    const before = audio('A', 30)
    const g = group('playlist', [audio('B', 5), audio('C', 5)])
    const l = setup([before, g])
    settings().transition = 'crossfade'
    const ia = rt.trigger(l.cues[0], 'go')!
    const ha = handles.get(ia.iid)!
    rt.trigger(l.cues[1], 'go')
    expect(ha.fades).toEqual([2]) // A faded out with the 2 s transition
    expect(started).toEqual(['A', 'B'])
    expect(rt.running(g.children[0].id)).toHaveLength(1) // B keeps playing
    void l
  })

  it('random plays each armed child once before repeating', async () => {
    const g = group('random', [audio('A', 0.1), audio('B', 0.1), audio('C', 0.1)])
    const l = setup([g])
    for (let k = 0; k < 3; k++) {
      rt.trigger(l.cues[0], 'go')
      await advance(200)
    }
    expect([...started].sort()).toEqual(['A', 'B', 'C'])
  })
})

describe('ducking', () => {
  it('ducks the other cues of the list while the ducking cue plays, then restores', async () => {
    const music = audio('M', 30)
    const voice = audio('V', 2)
    voice.triggers.duck = { enabled: true, amount: 12, fadeTime: 0.5 }
    const late = audio('L', 30, { transition: 'overlap' } as Partial<Cue>)
    const l = setup([music, voice, late])
    settings().transition = 'crossfade' // ducking must win over the transition
    const im = rt.trigger(l.cues[0])!
    rt.trigger(l.cues[1])
    const hm = handles.get(im.iid)!
    expect(hm.fades).toEqual([])
    expect(hm.ducks.at(-1)).toBe(0.25) // -12 dB
    const il = rt.trigger(l.cues[2])! // starts while ducked
    expect(handles.get(il.iid)!.ducks.at(-1)).toBe(0.25)
    await advance(2100)
    expect(hm.ducks.at(-1)).toBe(1)
  })
})

describe('transport cues', () => {
  it('start, pause, stop and arm/disarm act on their target', async () => {
    const a = audio('A', 10)
    const l = setup([a, make('pause', 'P', { targetId: a.id }), make('start', 'S', { targetId: a.id }), make('stop', 'X', { targetId: a.id, fadeTime: 0 }), make('disarm', 'D', { targetId: a.id })])
    rt.trigger(l.cues[2])
    expect(started).toEqual(['A'])
    rt.trigger(l.cues[1])
    expect(rt.running(a.id)[0].state).toBe('paused')
    rt.trigger(l.cues[2])
    expect(rt.running(a.id)[0].state).toBe('running')
    rt.trigger(l.cues[3])
    expect(rt.running(a.id)).toHaveLength(0)
    rt.trigger(l.cues[4])
    expect(a.armed).toBe(false)
  })

  it('goto moves the playhead, devamp can start the next cue', () => {
    const a = audio('A', 10)
    const l = setup([a, make('devamp', 'V', { targetId: a.id, startNext: true }), audio('N', 1), make('goto', 'G', { targetId: a.id })])
    rt.trigger(a)
    rt.trigger(l.cues[1])
    expect(started).toEqual(['A', 'N'])
    rt.trigger(l.cues[3])
    expect(l.playheadId).toBe(a.id)
  })

  it('load sets the start offset, reset forgets it', () => {
    const a = audio('A', 60)
    const l = setup([a, make('load', 'L', { targetId: a.id, loadTime: -10 })])
    rt.trigger(l.cues[1])
    expect(rt.loaded.get(a.id)).toBe(50)
    rt.resetCue(a)
    expect(rt.loaded.has(a.id)).toBe(false)
  })

  it('cart cues are never auto-removed', async () => {
    const j = audio('J', 0.1)
    setup([], [j])
    rt.trigger(j)
    await advance(200)
    expect(played).toEqual([])
  })
})
