import { describe, expect, it } from 'vitest'
import { migrateShow } from './migrate'
import { patchOf, type MicCue, type AudioCue, type FadeCue, type GroupCue, type VideoCue } from '../types'

const names = { cueName: (t: string) => t, list: 'Main', cart: 'Cart' }

/** shape written by CueRider 0.1 (v1) */
const v1 = {
  app: 'CueRider',
  version: 1,
  name: 'Mattina',
  cues: [
    { id: 'a', number: '1', name: 'Theme', type: 'audio', color: '', preWait: 0, continueMode: 'auto-continue', hotkey: 'Q', notes: '', disabled: false, file: 'C:\\s.wav', fileName: 's.wav', volume: -3, startAt: 0, endAt: 0, fadeIn: 0, fadeOut: 0, loop: true, fileDuration: 30, pan: 0, transition: 'default', transitionTime: 0 },
    { id: 'f', number: '2', name: 'Fade', type: 'fade', color: '', preWait: 0, continueMode: 'none', hotkey: '', notes: '', disabled: true, targetId: 'a', duration: 3, targetVolume: -20, stopWhenDone: false },
  ],
  cart: [
    { id: 's1', label: 'Jingle', color: '#8e4ec6', file: 'C:\\j.wav', fileName: 'j.wav', volume: 0, fadeIn: 0, fadeOut: 0.2, loop: false, fileDuration: 5, hotkey: 'F1', mode: 'toggle' },
    { id: 's2', label: '', color: '', file: '', fileName: '', volume: 0, fadeIn: 0, fadeOut: 0.2, loop: false, fileDuration: 0, hotkey: 'F2', mode: 'toggle' },
    { id: 's3', label: 'Risata', color: '', file: 'C:\\r.wav', fileName: 'r.wav', volume: 0, fadeIn: 0, fadeOut: 0.2, loop: false, fileDuration: 2, hotkey: 'F3', mode: 'restart' },
  ],
  settings: { buses: { queue: { deviceId: 'dev5', volume: -2 }, cart: { deviceId: 'dev6', volume: 0 } }, transition: 'crossfade', transitionTime: 1.5, autoRemovePlayed: true, panicFade: 1.5, goLockMs: 250, cartColumns: 4 },
}

describe('migrateShow', () => {
  it('converts a v1 show to a workspace with a list and a cart', () => {
    const s = migrateShow(v1, names)
    expect(s.version).toBe(2)
    expect(s.lists.map((l) => l.kind)).toEqual(['list', 'cart'])
    const [main, cart] = s.lists
    expect(main.cues).toHaveLength(2)
    expect(main.playheadId).toBe('a')
    expect(s.activeListId).toBe(main.id)

    const a = main.cues[0] as AudioCue
    expect(a.triggers.hotkey).toBe('Q')
    expect(a.playCount).toBe(0) // loop → infinite
    expect(a.rate).toBe(1)
    expect(a.armed).toBe(true)
    expect('hotkey' in a).toBe(false)
    expect('loop' in a).toBe(false)

    const f = main.cues[1] as FadeCue
    expect(f.level).toEqual({ enabled: true, value: -20 })
    expect(f.armed).toBe(false)
    expect(f.skipIfDisarmed).toBe(true)

    // empty slots are dropped, positions kept
    expect(cart.cues).toHaveLength(2)
    expect(cart.cues[0].triggers.hotkey).toBe('F1')
    expect(cart.cues[0].triggers.secondTrigger).toBe('panic')
    expect(cart.cues[1].cartPos).toEqual({ r: 0, c: 2 })
    expect(cart.cues[1].triggers.secondTrigger).toBe('hardStopRestart')

    expect(patchOf(s.settings, 'queue')?.deviceId).toBe('dev5')
    expect(s.settings.autoRemovePlayed).toBe(true)
    expect(s.settings.osc.port).toBe(53000)
    expect('cartColumns' in s.settings).toBe(false)
  })

  it('maps the oldest v1 settings (master volume + single device)', () => {
    const s = migrateShow({ app: 'CueRider', version: 1, name: 'x', cues: [], cart: [], settings: { masterVolume: -6, outputDeviceId: 'old' } }, names)
    expect(s.settings.buses.queue).toEqual({ patchId: 'patch1', volume: -6, name: '', enabled: true })
    expect(s.settings.patches[0]).toMatchObject({ id: 'patch1', deviceId: 'old', nativeDevice: '', outputs: 2 })
  })

  it('round-trips v2 and fills new fields in nested groups', () => {
    const s = migrateShow(v1, names)
    const g = { id: 'g', type: 'group', name: 'G', number: '3', children: [{ id: 'k', type: 'audio', name: 'kid' }] }
    s.lists[0].cues.push(g as never)
    const again = migrateShow(JSON.parse(JSON.stringify(s)), names)
    const grp = again.lists[0].cues[2] as GroupCue
    expect(grp.mode).toBe('timeline')
    expect((grp.children[0] as AudioCue).slices).toEqual([])
    expect(again.lists[0].id).toBe(s.lists[0].id)
  })

  it('keeps default triggers when the saved value is not an object', () => {
    const s = migrateShow({ app: 'CueRider', version: 1, name: 'x', cues: [{ id: 'a', type: 'audio', hotkey: 'Q', triggers: null }], cart: [] }, names)
    const a = s.lists[0].cues[0]
    expect(a.triggers.hotkey).toBe('Q')
    expect(a.triggers.secondTrigger).toBe('nothing')
  })

  it('loads unknown cue types as memos', () => {
    const s = migrateShow({ app: 'CueRider', version: 1, name: 'x', cues: [{ id: 'a', type: 'hologram' }, { id: 'b', type: 'toString' }], cart: [] }, names)
    expect(s.lists[0].cues.map((c) => c.type)).toEqual(['memo', 'memo'])
  })

  it('fills the multibus settings and per-list default buses of older shows', () => {
    const s = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [
          { id: 'l', kind: 'list', name: 'L', cues: [{ id: 'a', type: 'audio', bus: 'nowhere' }] },
          { id: 'c', kind: 'cart', name: 'C', cues: [] },
          { id: 'm', kind: 'list', name: 'M', cues: [], bus: 'bus3' },
        ],
        settings: { buses: { queue: { deviceId: 'd1', volume: -3 }, cart: { deviceId: 'd2', volume: 0 } } },
      },
      names,
    )
    // bus3 is used by a list: it stays; the unused, never set up bus2 / bus4 are gone
    expect(Object.keys(s.settings.buses).sort()).toEqual(['bus3', 'cart', 'queue'])
    expect(s.settings.buses.queue).toEqual({ patchId: 'patch1', volume: -3, name: '', enabled: true })
    expect(patchOf(s.settings, 'queue')?.deviceId).toBe('d1')
    expect(patchOf(s.settings, 'cart')?.deviceId).toBe('d2')
    expect(patchOf(s.settings, 'bus3')?.deviceId).toBe('')
    expect(s.lists.map((l) => l.bus)).toEqual(['queue', 'cart', 'bus3'])
    expect((s.lists[0].cues[0] as AudioCue).bus).toBe('auto')
  })

  it('turns the routing of each bus into audio patches', () => {
    const s = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [],
        settings: {
          buses: {
            queue: { nativeDevice: 'asio:X', outStart: 2, outMono: false },
            cart: { nativeDevice: 'asio:X', outStart: 4, outMono: true },
            'bus-a': { nativeDevice: 'asio:X', outStart: 2, outMono: false, name: 'A' },
          },
          audition: { enabled: true, nativeDevice: '', outStart: 0, outMono: false },
        },
      },
      names,
    )
    const p = s.settings.patches
    // queue and bus-a had the same routing: one patch
    expect(p.map((x) => x.id)).toEqual(['patch1', 'patch2', 'patch3'])
    expect(s.settings.buses.queue.patchId).toBe('patch1')
    expect(s.settings.buses['bus-a'].patchId).toBe('patch1')
    expect(p[0]).toMatchObject({ nativeDevice: 'asio:X', outputs: 2, routes: [{ out: 0, ch: 2, db: 0 }, { out: 1, ch: 3, db: 0 }] })
    // mono on one channel: a patch with one output
    expect(s.settings.buses.cart.patchId).toBe('patch2')
    expect(p[1]).toMatchObject({ outputs: 1, routes: [{ out: 0, ch: 4, db: 0 }] })
    expect(s.settings.audition.patchId).toBe('patch3')
    expect('outStart' in s.settings.buses.queue).toBe(false)
    expect('nativeDevice' in s.settings.audition).toBe(false)
  })

  it('keeps saved patches and cleans what does not fit', () => {
    const s = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [{ id: 'l', kind: 'list', name: 'L', cues: [{ id: 'a', type: 'audio', matrix: [[0, null], ['x', -6]], outLevels: [0, 'loud'], fileChannels: 2 }] }],
        settings: {
          patches: [
            { id: 'main', name: 'PA', nativeDevice: 'asio:X', outputs: 4, routes: [{ out: 0, ch: 6, db: -3 }, { out: 9, ch: 0, db: 0 }] },
            { id: 'main', name: 'dup' },
            { id: 'mon', outputs: 99 },
          ],
          buses: { queue: { patchId: 'mon' }, cart: { patchId: 'gone' } },
          audition: { patchId: 'main' },
        },
      },
      names,
    )
    expect(s.settings.patches.map((p) => [p.id, p.outputs])).toEqual([
      ['main', 4],
      ['mon', 16],
    ])
    expect(s.settings.patches[0].routes).toEqual([{ out: 0, ch: 6, db: -3 }])
    expect(s.settings.buses.queue.patchId).toBe('mon')
    expect(s.settings.buses.cart.patchId).toBe('main')
    expect(s.settings.audition.patchId).toBe('main')
    const a = s.lists[0].cues[0] as AudioCue
    expect(a.matrix).toEqual([
      [0, null],
      [null, -6],
    ])
    expect(a.outLevels).toEqual([0, 0])
  })

  it('keeps the audio inputs and leaves Mic cues on a missing one without it', () => {
    const s = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [{ id: 'l', kind: 'list', name: 'L', cues: [{ id: 'm', type: 'mic', input: 'gone' }, { id: 'n', type: 'mic', input: 'in1', matrix: [[0, 'x']] }] }],
        settings: {
          inputs: [
            { id: 'in1', name: 'Guest', device: 'virtual:daw-in:2', channels: [0, 1] },
            { id: 'in1', name: 'dup' },
            { id: 'in2', channels: ['a'], enabled: false },
          ],
        },
      },
      names,
    )
    expect(s.settings.inputs).toEqual([
      { id: 'in1', name: 'Guest', device: 'virtual:daw-in:2', channels: [0, 1] },
      { id: 'in2', name: '', device: '', channels: [0], enabled: false },
    ])
    const [m, n] = s.lists[0].cues as MicCue[]
    expect(m.input).toBe('')
    expect(m.volume).toBe(0)
    expect(n.input).toBe('in1')
    expect(n.matrix).toEqual([[0, null]])
  })

  it('moves the old engine-wide block size to the ASIO devices in use', () => {

    const s = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [],
        settings: {
          audioBuffer: 128,
          audioBuffers: { 'asio:Old': 0 },
          buses: { queue: { nativeDevice: 'asio:Studio USB ASIO Driver' }, bus2: { nativeDevice: 'wasapi:{abc}' } },
        },
      },
      names,
    )
    expect(s.settings.audioBuffers).toEqual({ 'asio:Studio USB ASIO Driver': 128 })
    expect('audioBuffer' in s.settings).toBe(false)
  })

  it('keeps the buses a show set up and points lost buses back to the defaults', () => {
    const s = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [{ id: 'l', kind: 'list', name: 'L', bus: 'gone', cues: [{ id: 'a', type: 'audio', bus: 'gone' }, { id: 'b', type: 'audio', bus: 'bus-x1' }] }],
        settings: {
          buses: { queue: {}, bus2: { name: 'Control' }, bus4: {}, 'bus-x1': { name: 'Studio', volume: -6 }, cart: {} },
          videoBus: 'gone',
        },
      },
      names,
    )
    expect(Object.keys(s.settings.buses)).toEqual(['queue', 'bus2', 'bus-x1', 'cart'])
    expect(s.settings.buses['bus-x1']).toMatchObject({ name: 'Studio', volume: -6, patchId: 'patch1' })
    expect(s.lists[0].bus).toBe('queue')
    expect((s.lists[0].cues as AudioCue[]).map((c) => c.bus)).toEqual(['auto', 'bus-x1'])
    expect(s.settings.videoBus).toBe('auto')
  })

  it('keeps the OBS output of older shows as the first web output', () => {
    const old = migrateShow(
      { app: 'CueRider', version: 2, name: 'x', lists: [{ id: 'l', kind: 'list', name: 'L', cues: [{ id: 'v', type: 'video', target: 'obs' }] }], settings: { videoTarget: 'obs' } },
      names,
    )
    expect(old.settings.webOutputs).toEqual([{ id: 'obs', name: '' }])
    expect(old.settings.videoTarget).toBe('obs')
    expect((old.lists[0].cues[0] as VideoCue).target).toBe('obs')
    const many = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [{ id: 'l', kind: 'list', name: 'L', cues: [{ id: 'v', type: 'video', target: 'gone' }, { id: 'w', type: 'video', target: 'out-b' }] }],
        settings: { webOutputs: [{ id: 'out-a', name: 'Streaming' }, { id: 'out-b', name: 'Ledwall' }, { id: 'bad id!' }] },
      },
      names,
    )
    expect(many.settings.webOutputs.map((o) => o.id)).toEqual(['out-a', 'out-b'])
    expect((many.lists[0].cues as VideoCue[]).map((c) => c.target)).toEqual(['out-a', 'out-b'])
  })

  it('keeps the video buses: windows (the old one first), NDI sources, web outputs', () => {
    const old = migrateShow({ app: 'CueRider', version: 2, name: 'x', lists: [{ id: 'l', kind: 'list', name: 'L', cues: [{ id: 'v', type: 'video', target: 'window' }] }], settings: {} }, names)
    expect(old.settings.windowOutputs).toEqual([{ id: 'window', name: '' }])
    expect(old.settings.ndiOutputs).toEqual([])
    expect((old.lists[0].cues[0] as VideoCue).target).toBe('window')
    const many = migrateShow(
      {
        app: 'CueRider',
        version: 2,
        name: 'x',
        lists: [{ id: 'l', kind: 'list', name: 'L', cues: [{ id: 'v', type: 'video', target: 'ndi-1' }, { id: 'w', type: 'video', target: 'win-2' }] }],
        settings: {
          windowOutputs: [{ id: 'window', name: 'Stage' }, { id: 'win-2', name: 'Ledwall' }],
          ndiOutputs: [{ id: 'ndi-1', name: 'Control', width: 1280, height: 720, fps: 50 }, { id: 'ndi-2', fps: 33, enabled: false }, { id: 'window' }],
          webOutputs: [],
          videoTarget: 'ndi-1',
        },
      },
      names,
    )
    expect(many.settings.windowOutputs.map((o) => o.id)).toEqual(['window', 'win-2'])
    // a repeated id is dropped; odd values get the defaults
    expect(many.settings.ndiOutputs).toEqual([
      { id: 'ndi-1', name: 'Control', width: 1280, height: 720, fps: 50 },
      { id: 'ndi-2', name: '', width: 1920, height: 1080, fps: 25, enabled: false },
    ])
    expect(many.settings.videoTarget).toBe('ndi-1')
    expect((many.lists[0].cues as VideoCue[]).map((c) => c.target)).toEqual(['ndi-1', 'win-2'])
  })

  it('rejects other files', () => {
    expect(() => migrateShow({ foo: 1 }, names)).toThrow()
  })
})
