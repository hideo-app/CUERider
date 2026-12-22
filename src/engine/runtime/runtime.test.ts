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
  replans: number[] = []
  replan(p: { playCount: number }) {
    this.replans.push(p.playCount)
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
    videoTargetOf: (c) => ('target' in c ? String(c.target) : ''),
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

describe('cart transition', () => {
  /** A then B started in a cart, with a cue of the main list playing under them */
  function play(mode?: CueList['transition'], extra: Partial<Cue> = {}) {
    const [m, a, b] = [audio('M', 30), audio('A', 30), audio('B', 30, extra)]
    setup([m], [a, b])
    settings().transition = 'cut' // the show's mode is for the cue lists
    lists[1].transition = mode
    const [im, ia] = [m, a].map((c) => handles.get(rt.trigger(c)!.iid)!)
    rt.trigger(b)
    expect(im.fades).toEqual([]) // other lists are never touched
    return ia.fades
  }
  it('overlaps unless the cart says otherwise', () => {
    expect(play()).toEqual([])
    expect(play('overlap')).toEqual([])
  })
  it('fades or cuts the cues of the cart', () => {
    expect(play('fadeout')).toEqual([2])
    expect(play('crossfade')).toEqual([2])
    expect(play('cut')).toEqual([0])
  })
  it("a cue's own transition wins", () => {
    expect(play('cut', { transition: 'overlap' } as Partial<Cue>)).toEqual([])
  })
})

describe('a cart pad held down', () => {
  const pad = (seconds: number, extra: Partial<Cue> = {}) => {
    const a = audio('A', seconds, extra)
    setup([], [a])
    return a
  }
  const replans = () => [...handles.values()].map((h) => h.replans)

  it('loops what plays after 3 s, without changing the cue', async () => {
    const a = pad(30)
    rt.press(a)
    await advance(2900)
    expect(rt.instances[0].loop).toBe(false)
    await advance(200)
    expect(replans()).toEqual([[0]])
    expect(rt.instances[0]).toMatchObject({ loop: true, heldLoop: true })
    expect((a as { playCount?: number }).playCount).toBe(1)
    rt.release(a)
    expect(rt.instances).toHaveLength(1) // goes on after the release
  })
  it('a new tap fades the loop out; a start nobody taps does not', async () => {
    const a = pad(30)
    rt.press(a)
    await advance(3100)
    rt.release(a)
    const h = [...handles.values()][0]
    rt.trigger(a) // clock, timecode, OSC
    expect(h.fades).toEqual([])
    rt.press(a)
    expect(h.fades).toEqual([settings().panicFade])
    await advance(4000) // that press, held, starts nothing
    expect(started).toEqual(['A'])
  })
  it('a pad playing without the loop is left alone by a new tap', () => {
    const a = pad(30)
    rt.press(a)
    rt.press(a)
    expect([...handles.values()].map((h) => h.fades)).toEqual([[]])
  })
  it('released before, or in a cue list, it does not', async () => {
    const a = pad(30)
    rt.press(a)
    await advance(2000)
    rt.release(a)
    await advance(2000)
    expect(replans()).toEqual([[]])
    const b = audio('B', 30)
    setup([b])
    rt.press(b)
    await advance(4000)
    expect(replans()).toEqual([[]])
  })
  it('a sound that ended meanwhile starts again, looped; not after a panic', async () => {
    const a = pad(1)
    rt.press(a)
    await advance(3100)
    expect(started).toEqual(['A', 'A'])
    expect(rt.instances[0].loop).toBe(true)
    const b = pad(1)
    rt.press(b)
    await advance(1500)
    rt.panic(0)
    await advance(3000)
    expect(started).toEqual(['A'])
  })
  it('stopped by the press or while held, it stays stopped', async () => {
    const a = pad(30)
    a.triggers.secondTrigger = 'stop'
    rt.trigger(a)
    rt.press(a)
    await advance(3100)
    expect(rt.instances).toHaveLength(0)
    rt.press(a)
    rt.stop(rt.instances[0].iid, 0)
    await advance(3100)
    expect(rt.instances).toHaveLength(0)
  })
  it('hold-to-play keeps its meaning', async () => {
    const a = pad(30)
    a.triggers.onRelease = true
    rt.press(a)
    await advance(4000)
    expect(replans()).toEqual([[]])
    rt.release(a)
    expect(rt.instances).toHaveLength(0)
  })
  it('in its pre-wait it starts looped', async () => {
    const a = pad(1, { preWait: 4 })
    rt.press(a)
    await advance(3100)
    expect(rt.instances[0]).toMatchObject({ state: 'prewait', loop: true })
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

describe('taking over after a page reload', () => {
  it('adopts a playing cue: it stops, pauses and ends with its auto-follow, without starting again', async () => {
    const a = audio('A', 10, { continueMode: 'auto-follow' })
    const b = audio('B', 1)
    setup([a, b])
    const h = new FakeMedia(10, undefined, 6)
    await h.start()
    const inst = rt.adopt({ cue: a, iid: 'iOld1', parentIid: null, elapsed: 6, paused: false, preview: false, handle: h as unknown as Handle, onAir: true, postWaitLeft: null })!
    expect(inst.iid).toBe('iOld1')
    expect(started).toEqual([])
    rt.pause('iOld1')
    expect(inst.state).toBe('paused')
    rt.resume('iOld1')
    await advance(4100)
    // its end went to the as-run log (its start was written by the earlier page)
    expect(onAir).toEqual(['-A', '+B'])
    expect(started).toEqual(['B'])
  })

  it('keeps a playlist going from the item that was playing', async () => {
    const one = audio('one', 1)
    const two = audio('two', 1)
    const three = audio('three', 1)
    const g = make('group', 'G', { mode: 'playlist', children: [one, two, three] }) as GroupCue
    setup([g])
    rt.adopt({ cue: g, iid: 'gOld', parentIid: null, elapsed: 1.5, paused: false, preview: false, handle: null, onAir: false, postWaitLeft: null, playlist: { order: [one.id, two.id, three.id], index: 1 } })
    const h = new FakeMedia(1, undefined, 0.5)
    await h.start()
    rt.adopt({ cue: two, iid: 'tOld', parentIid: 'gOld', elapsed: 0.5, paused: false, preview: false, handle: h as unknown as Handle, onAir: true, postWaitLeft: null })
    expect(names()).toEqual(['G', 'two'])
    await advance(600)
    expect(started).toEqual(['three'])
    await advance(1100)
    expect(names()).toEqual([])
  })

  it('carries on a pre-wait that had begun', async () => {
    const a = audio('A', 1, { preWait: 2 })
    setup([a])
    rt.adopt({ cue: a, iid: 'pOld', parentIid: null, elapsed: 0, prewait: 1.5, paused: false, preview: false, handle: null, onAir: false, postWaitLeft: null })
    await advance(400)
    expect(started).toEqual([])
    await advance(200)
    expect(started).toEqual(['A'])
  })
})

describe('Mic cues', () => {
  it('play their input through the media handle, go on air and stop like audio', async () => {
    const m = make('mic', 'Guest', { input: 'in1', fadeIn: 0.5 })
    setup([m])
    rt.trigger(m, 'go')
    await advance(10)
    expect(started).toEqual(['Guest'])
    expect(onAir).toEqual(['+Guest'])
    rt.stop(rt.instances[0].iid, 0)
    expect(onAir).toEqual(['+Guest', '-Guest!'])
  })
})
