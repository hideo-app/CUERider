/** Default values for every cue type, list and workspace (pure, testable). */
import { CART_BUS, FIRST_WEB_OUTPUT, QUEUE_BUS, WINDOW_TARGET } from '../types'
import type { AudioPatch, BusSettings, Cue, CueList, CueType, GroupCue, ListKind, MediaCueFields, MidiTrigger, Show, ShowSettings, TextStyle, Triggers } from '../types'
import { uid } from '../utils/format'
import { straightRoutes } from './matrix'

export function defaultMidi(): MidiTrigger {
  return { enabled: false, kind: 'noteOn', channel: 0, data1: -1, data2Op: 'any', data2: 0 }
}

export function defaultTriggers(): Triggers {
  return {
    hotkey: '',
    onRelease: false,
    secondTrigger: 'nothing',
    midi: defaultMidi(),
    wallClock: { enabled: false, time: '12:00:00', days: [] },
    timecode: { enabled: false, time: '01:00:00:00' },
    network: { enabled: false, kind: 'osc', address: '', args: '' },
    duck: { enabled: false, amount: 12, fadeTime: 0.5 },
  }
}

/** id of the patch new shows start with */
export const FIRST_PATCH = 'patch1'

/** a patch with two outputs on the first two channels of the system default device */
export function defaultPatch(id = FIRST_PATCH): AudioPatch {
  return { id, name: '', nativeDevice: '', deviceId: '', outputs: 2, routes: straightRoutes(2) }
}

export function defaultBus(patchId = FIRST_PATCH): BusSettings {
  return { patchId, volume: 0, name: '', enabled: true }
}

export function defaultSettings(): ShowSettings {
  return {
    patches: [defaultPatch()],
    inputs: [],
    buses: { [QUEUE_BUS]: defaultBus(), [CART_BUS]: defaultBus() },
    audition: { enabled: false, patchId: FIRST_PATCH, volume: 0 },
    audioBuffers: {},
    audioRates: {},
    webOutputs: [{ id: FIRST_WEB_OUTPUT, name: '' }],
    windowOutputs: [{ id: WINDOW_TARGET, name: '' }],
    ndiOutputs: [],
    obsOutputs: [],
    loudnessTarget: -23,
    loudnessAuto: true,
    loudnessAutoNormalize: false,
    transition: 'crossfade',
    transitionTime: 2,
    autoRemovePlayed: false,
    goOnDoubleClick: true,
    panicFade: 1.5,
    goLockMs: 250,
    autoNumber: true,
    activeNewestFirst: false,
    videoTarget: 'window',
    videoHardwareDecode: true,
    videoBus: 'auto',
    osc: { enabled: false, port: 53000, passcode: '' },
    midi: { enabled: false, inputId: '', outputId: '', go: defaultMidi(), stop: defaultMidi(), pause: defaultMidi(), msc: { enabled: false, device: 1 } },
    timecode: { enabled: false, source: 'mtc', midiInputId: '', ltcInput: '', ltcChannel: 0, fps: 25 },
  }
}

export function defaultTextStyle(): TextStyle {
  return {
    font: 'Inter, Segoe UI, sans-serif',
    size: 48,
    bold: true,
    italic: false,
    color: '#ffffff',
    background: 'rgba(0,0,0,0.6)',
    align: 'left',
    position: 'lowerThird',
    offsetX: 0,
    offsetY: 0,
  }
}

export function mediaDefaults(): MediaCueFields {
  return {
    file: '',
    fileName: '',
    volume: 0,
    trim: 0,
    startAt: 0,
    endAt: 0,
    fadeIn: 0,
    fadeOut: 0,
    playCount: 1,
    slices: [],
    firstSlicePlayCount: 1,
    rate: 1,
    preservePitch: true,
    fileDuration: 0,
    fileChannels: 0,
    matrix: [],
    outLevels: [],
    pan: 0,
    bus: 'auto',
    transition: 'default',
    transitionTime: 0,
  }
}

/** default cue names, injected by the caller (translated) */
export type NameFn = (type: CueType) => string

export function createCue(type: CueType, number: string, name: NameFn): Cue {
  const base = {
    id: uid(),
    number,
    name: name(type),
    color: '',
    notes: '',
    preWait: 0,
    postWait: 0,
    continueMode: 'none' as const,
    armed: true,
    skipIfDisarmed: false,
    flagged: false,
    triggers: defaultTriggers(),
  }
  switch (type) {
    case 'audio':
      return { ...base, ...mediaDefaults(), type }
    case 'video':
      return { ...base, ...mediaDefaults(), type, fit: 'contain', holdLastFrame: false, target: 'window', opacity: 1, fadePicture: true }
    case 'text':
      return { ...base, type, text: '', style: defaultTextStyle(), duration: 0, fadeIn: 0.3, fadeOut: 0.3, target: 'window', opacity: 1 }
    case 'group':
      return { ...base, type, mode: 'timeline', children: [], collapsed: false, shuffle: false, loop: false, crossfade: false, crossfadeTime: 2 } satisfies GroupCue
    case 'fade':
      return {
        ...base,
        type,
        targetId: '',
        duration: 5,
        curve: 'scurve',
        intensity: 0.5,
        relative: false,
        level: { enabled: true, value: -60 },
        pan: { enabled: false, value: 0 },
        rate: { enabled: false, value: 1 },
        opacity: { enabled: false, value: 0 },
        matrix: { enabled: false, matrix: [], outLevels: [] },
        effects: { enabled: false, targets: [] },
        geometry: {
          x: { enabled: false, value: 0 },
          y: { enabled: false, value: 0 },
          scale: { enabled: false, value: 1 },
          rotation: { enabled: false, value: 0 },
          crop: { enabled: false, value: { l: 0, r: 0, t: 0, b: 0 } },
        },
        stopWhenDone: true,

      }
    case 'stop':
      return { ...base, type, targetId: '', fadeTime: 1 }
    case 'load':
      return { ...base, type, targetId: '', loadTime: 0 }
    case 'devamp':
      return { ...base, type, targetId: '', devampMode: 'slice', startNext: false, stopTarget: false }
    case 'target':
      return { ...base, type, targetId: '', newTargetId: '' }
    case 'start':
    case 'pause':
    case 'reset':
    case 'goto':
    case 'arm':
    case 'disarm':
      return { ...base, type, targetId: '' }
    case 'wait':
      return { ...base, type, duration: 5 }
    case 'memo':
      return { ...base, type }
    case 'network':
      return { ...base, type, protocol: 'osc', host: '127.0.0.1', port: 53000, address: '/go', args: '', text: '', textEnd: '', url: 'http://', method: 'GET', body: '' }
    case 'midi':
      return {
        ...base,
        type,
        outputId: '',
        kind: 'noteOn',
        channel: 1,
        data1: 60,
        data2: 127,
        hold: false,
        duration: 0,
        msc: { device: 127, format: 0x10, command: 0x01, q: '1', list: '', path: '' },
        sysex: 'F0 7D 00 F7',
        file: '',
        fileName: '',
        fileDuration: 0,
      }
    case 'timecode':
      return { ...base, type, mode: 'mtc', start: '01:00:00:00', fps: 25, duration: 0, outputId: '', bus: 'auto', level: -12 }
    case 'mic':
      return { ...base, type, input: '', bus: 'auto', volume: 0, matrix: [], outLevels: [], pan: 0, fadeIn: 0, fadeOut: 0.5, duration: 0 }
  }
}

export function createList(kind: ListKind, name: string): CueList {
  return { id: uid(), name, kind, cues: [], playheadId: null, rows: 4, cols: 4, bus: kind === 'cart' ? 'cart' : 'queue' }
}

export function emptyShow(names: { show: string; list: string; cart: string }): Show {
  const list = createList('list', names.list)
  const cart = createList('cart', names.cart)
  return { app: 'CueRider', version: 2, name: names.show, lists: [list, cart], activeListId: list.id, settings: defaultSettings() }
}
