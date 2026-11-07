/** Default values for every cue type, list and workspace (pure, testable). */
import { CART_BUS, FIRST_WEB_OUTPUT, QUEUE_BUS, WINDOW_TARGET } from '../types'
import type { BusSettings, Cue, NativeRouting, CueList, CueType, GroupCue, ListKind, MediaCueFields, MidiTrigger, Show, ShowSettings, TextStyle, Triggers } from '../types'
import { uid } from '../utils/format'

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
    duck: { enabled: false, amount: 12, fadeTime: 0.5 },
  }
}

export function defaultRouting(): NativeRouting {
  return { nativeDevice: '', outStart: 0, outMono: false }
}

export function defaultBus(): BusSettings {
  return { deviceId: '', volume: 0, name: '', enabled: true, ...defaultRouting() }
}

export function defaultSettings(): ShowSettings {
  return {
    buses: { [QUEUE_BUS]: defaultBus(), [CART_BUS]: defaultBus() },
    audition: { enabled: false, deviceId: '', volume: 0, ...defaultRouting() },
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
    midi: { enabled: false, inputId: '', outputId: '', go: defaultMidi(), stop: defaultMidi(), pause: defaultMidi() },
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
      return { ...base, type, protocol: 'osc', host: '127.0.0.1', port: 53000, address: '/go', args: '', url: 'http://', method: 'GET', body: '' }
    case 'midi':
      return { ...base, type, outputId: '', kind: 'noteOn', channel: 1, data1: 60, data2: 127, hold: false, duration: 0 }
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
