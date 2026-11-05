import { defineStore } from 'pinia'
import { computed, reactive, ref, watch } from 'vue'
import type { BusId, CartSlot, Cue, CueType, MediaCue, TransitionMode } from '../types'
import { isMediaCue } from '../types'
import { dbToGain, uid } from '../utils/format'
import { mediaUrl } from '../platform'
import { audioEngine } from '../engine/audioEngine'
import { videoBridge, VideoProxy } from '../engine/videoBridge'
import { Timer, TimerHandle, type Handle } from '../engine/handle'
import type { MediaVoice, VoiceOptions } from '../engine/mediaVoice'
import { useShowStore } from './show'
import { t, type MessageKey } from '../i18n'

export type RunState = 'prewait' | 'running' | 'paused' | 'stopping'

/** how a cue was fired: transitions apply only to GO / hotkey, auto-remove only to queue cues */
export type FireVia = 'go' | 'hotkey' | 'chain' | 'preview'

export interface RunningCue {
  iid: string
  source: 'cue' | 'cart'
  refId: string
  number: string
  name: string
  color: string
  type: CueType | 'cart'
  state: RunState
  elapsed: number
  duration: number
  prewaitElapsed: number
  prewaitDuration: number
  loop: boolean
  /** media that can be scrubbed / rewound */
  seekable: boolean
  /** video destination, for transitions between videos on the same output */
  videoTarget?: string
}

interface Control {
  handle: Handle | null
  prewait: Timer | null
}

export interface Toast {
  id: string
  text: string
  kind: 'error' | 'info'
}

export const TRANSITION_MODES: TransitionMode[] = ['crossfade', 'fadeout', 'cut', 'overlap']
export function transitionLabel(m: TransitionMode): string {
  return t(`transition.${m}` as MessageKey)
}

export const useTransportStore = defineStore('transport', () => {
  const showStore = useShowStore()
  const running = ref<RunningCue[]>([])
  const controls = new Map<string, Control>()
  const toasts = ref<Toast[]>([])
  const allPaused = ref(false)
  let lastGo = 0
  let lastStopAll = 0

  const settings = computed(() => showStore.show.settings)

  function notify(text: string, kind: Toast['kind'] = 'error') {
    const t = { id: uid(), text, kind }
    toasts.value.push(t)
    setTimeout(() => (toasts.value = toasts.value.filter((x) => x.id !== t.id)), 6000)
  }

  function cueMsg(cue: Cue, msg: string) {
    return t('err.cue', { n: cue.number, name: cue.name, msg })
  }

  /** cueId → most recent running instance (for list highlighting) */
  const runningByRef = computed(() => {
    const m = new Map<string, RunningCue>()
    for (const r of running.value) m.set(r.refId, r)
    return m
  })

  function remove(iid: string) {
    controls.get(iid)?.prewait?.cancel()
    controls.delete(iid)
    running.value = running.value.filter((r) => r.iid !== iid)
  }

  function getRun(iid: string) {
    return running.value.find((r) => r.iid === iid)
  }

  function nextCueAfter(cue: Cue): Cue | null {
    const list = showStore.cues
    let i = list.findIndex((c) => c.id === cue.id) + 1
    while (i < list.length && list[i].disabled) i++
    return list[i] ?? null
  }

  function voiceOptsFor(c: { file: string; volume: number; startAt?: number; endAt?: number; fadeIn: number; fadeOut: number; loop: boolean; pan?: number }): VoiceOptions {
    return {
      url: mediaUrl(c.file),
      volumeDb: c.volume,
      startAt: c.startAt ?? 0,
      endAt: c.endAt ?? 0,
      fadeIn: c.fadeIn,
      fadeOut: c.fadeOut,
      loop: c.loop,
      pan: c.pan ?? 0,
    }
  }

  /** running instances targeted by a fade/stop cue */
  function targetsOf(targetId: string, exceptIid: string): string[] {
    return running.value.filter((r) => r.iid !== exceptIid && (targetId === '' || r.refId === targetId)).map((r) => r.iid)
  }

  // ---------- transitions ----------
  function transitionOf(cue: MediaCue): { mode: TransitionMode; time: number } {
    const mode = cue.transition && cue.transition !== 'default' ? cue.transition : settings.value.transition
    const time = cue.transitionTime > 0 ? cue.transitionTime : settings.value.transitionTime
    return { mode, time }
  }

  /**
   * A new queue media cue is starting: deal with queue media of the same kind already
   * playing (audio → audio, video → video on the same output). Returns the fade-in to use.
   */
  function applyTransition(cue: MediaCue, iid: string): number {
    const { mode, time } = transitionOf(cue)
    if (mode === 'overlap') return cue.fadeIn
    const target = cue.type === 'video' ? cue.target : undefined
    const others = running.value.filter(
      (r) => r.iid !== iid && r.source === 'cue' && r.type === cue.type && r.videoTarget === target && (r.state === 'running' || r.state === 'paused'),
    )
    if (!others.length) return cue.fadeIn
    for (const o of others) stopInstance(o.iid, mode === 'cut' ? 0 : time)
    return mode === 'crossfade' && cue.fadeIn <= 0 ? time : cue.fadeIn
  }

  function createHandle(cue: Cue, iid: string, fadeIn?: number): Handle | null {
    switch (cue.type) {
      case 'audio': {
        if (!cue.file) throw new Error(t('err.noAudioFile', { n: cue.number }))
        const v: MediaVoice = audioEngine()
          .bus('queue')
          .createVoice({ ...voiceOptsFor(cue), fadeIn: fadeIn ?? cue.fadeIn })
        v.onError = (m) => notify(cueMsg(cue, m))
        return v
      }
      case 'video': {
        if (!cue.file) throw new Error(t('err.noVideoFile', { n: cue.number }))
        const { url: _url, ...opts } = voiceOptsFor(cue)
        const p = new VideoProxy(iid, cue.target, cue.file, { ...opts, fadeIn: fadeIn ?? cue.fadeIn }, cue.fit, cue.holdLastFrame, cue.fileDuration)
        p.onError = (m) => notify(cueMsg(cue, m))
        return p
      }
      case 'fade': {
        const ids = targetsOf(cue.targetId, iid)
        if (!cue.targetId) notify(t('err.fadeNoTarget', { n: cue.number }), 'info')
        for (const t of ids) {
          const ctl = controls.get(t)
          if (!ctl) continue
          if (ctl.handle) {
            ctl.handle.fadeTo(dbToGain(cue.targetVolume), cue.duration, cue.stopWhenDone)
            const r = getRun(t)
            if (r && cue.stopWhenDone) r.state = 'stopping'
          } else if (cue.stopWhenDone) remove(t)
        }
        return new TimerHandle(cue.duration)
      }
      case 'stop': {
        for (const t of targetsOf(cue.targetId, iid)) stopInstance(t, cue.fadeTime)
        return new TimerHandle(cue.fadeTime)
      }
      case 'wait':
        return new TimerHandle(cue.duration)
      case 'memo':
        return null
    }
  }

  function fire(cue: Cue, via: FireVia = 'hotkey', depth = 0) {
    if (depth > 200) return // guard against runaway chains
    if (cue.disabled) {
      const n = nextCueAfter(cue)
      if (n && cue.continueMode !== 'none') fire(n, 'chain', depth + 1)
      return
    }
    audioEngine().unlock()
    const iid = uid()
    const run: RunningCue = reactive({
      iid,
      source: 'cue',
      refId: cue.id,
      number: cue.number,
      name: cue.name,
      color: cue.color,
      type: cue.type,
      state: 'running',
      elapsed: 0,
      duration: 0,
      prewaitElapsed: 0,
      prewaitDuration: cue.preWait,
      loop: 'loop' in cue ? cue.loop : false,
      seekable: isMediaCue(cue),
      videoTarget: cue.type === 'video' ? cue.target : undefined,
    })
    const ctl: Control = { handle: null, prewait: null }
    controls.set(iid, ctl)
    running.value.push(run)

    const chainNext = () => {
      const n = nextCueAfter(cue)
      if (n) fire(n, 'chain', depth + 1)
    }

    /** "auto-remove played": drop the cue from the list once it has played */
    const played = () => {
      if (via !== 'preview' && settings.value.autoRemovePlayed) showStore.removeCue(cue.id)
    }

    const startAction = async () => {
      ctl.prewait = null
      run.state = 'running'
      let fadeIn: number | undefined
      if (isMediaCue(cue) && (via === 'go' || via === 'hotkey')) fadeIn = applyTransition(cue, iid)
      let handle: Handle | null
      try {
        handle = createHandle(cue, iid, fadeIn)
      } catch (e) {
        notify(String((e as Error).message ?? e))
        remove(iid)
        if (cue.continueMode !== 'none') chainNext()
        return
      }
      if (!handle) {
        remove(iid)
        if (cue.continueMode !== 'none') chainNext()
        played()
        return
      }
      ctl.handle = handle
      handle.onEnded = () => {
        remove(iid)
        if (cue.continueMode === 'auto-follow') chainNext()
        played()
      }
      if (cue.continueMode === 'auto-continue') chainNext()
      try {
        await handle.start()
        if (allPaused.value) {
          handle.pause()
          run.state = 'paused'
        }
      } catch (e) {
        notify(cueMsg(cue, String((e as Error).message ?? e)))
        handle.onEnded = undefined
        handle.stop(0)
        remove(iid)
      }
    }

    if (cue.preWait > 0) {
      run.state = 'prewait'
      ctl.prewait = new Timer(cue.preWait, startAction)
      ctl.prewait.start()
      if (allPaused.value) ctl.prewait.pause()
    } else startAction()
  }

  /** GO: fire the cue under the playhead and move the playhead past its chain */
  function go() {
    const now = performance.now()
    if (now - lastGo < settings.value.goLockMs) return
    lastGo = now
    const list = showStore.cues
    let idx = showStore.playheadIndex
    while (idx >= 0 && idx < list.length && list[idx].disabled) idx++
    const cue = list[idx]
    if (!cue) return
    if (allPaused.value) resumeAll()
    let i = idx
    while (i < list.length - 1 && list[i].continueMode !== 'none') i++
    i++
    while (i < list.length && list[i].disabled) i++
    const nextId = list[i]?.id ?? null
    fire(cue, 'go')
    showStore.setPlayhead(nextId)
    if (nextId) showStore.selectedIds = [nextId]
  }

  function stopInstance(iid: string, fade = 0) {
    const ctl = controls.get(iid)
    const run = getRun(iid)
    if (!ctl || !run) return
    if (!ctl.handle) {
      remove(iid)
      return
    }
    if (ctl.handle.paused) fade = 0
    run.state = 'stopping'
    ctl.handle.stop(fade)
  }

  function stopAll() {
    const now = performance.now()
    // second press within 1s = hard stop
    const fade = now - lastStopAll < 1000 ? 0 : settings.value.panicFade
    lastStopAll = now
    for (const r of [...running.value]) stopInstance(r.iid, fade)
    allPaused.value = false
    if (fade === 0) videoBridge().post({ t: 'clear' })
  }

  function pauseInstance(iid: string) {
    const ctl = controls.get(iid)
    const run = getRun(iid)
    if (!ctl || !run) return
    ctl.prewait?.pause()
    ctl.handle?.pause()
    run.state = 'paused'
  }

  function resumeInstance(iid: string) {
    const ctl = controls.get(iid)
    const run = getRun(iid)
    if (!ctl || !run) return
    if (ctl.prewait) {
      ctl.prewait.resume()
      run.state = 'prewait'
    } else {
      ctl.handle?.resume()
      run.state = 'running'
    }
  }

  function togglePauseInstance(iid: string) {
    const run = getRun(iid)
    if (!run) return
    if (run.state === 'paused') resumeInstance(iid)
    else pauseInstance(iid)
  }

  /** jump to a position (seconds from the trimmed start) */
  function seekInstance(iid: string, t: number) {
    const ctl = controls.get(iid)
    const run = getRun(iid)
    if (!ctl?.handle?.seek || !run || run.state === 'stopping') return
    const max = run.duration > 0 ? run.duration : Infinity
    const to = Math.max(0, Math.min(t, max))
    ctl.handle.seek(to)
    run.elapsed = to
  }

  function nudgeInstance(iid: string, delta: number) {
    const run = getRun(iid)
    if (run) seekInstance(iid, run.elapsed + delta)
  }

  function pauseAll() {
    allPaused.value = true
    for (const r of running.value) if (r.state !== 'stopping') pauseInstance(r.iid)
  }

  function resumeAll() {
    allPaused.value = false
    for (const r of running.value) if (r.state === 'paused') resumeInstance(r.iid)
  }

  function togglePauseAll() {
    if (allPaused.value) resumeAll()
    else pauseAll()
  }

  /** stop every running instance of a given cue / cart slot */
  function stopRef(refId: string, fade = 0) {
    for (const r of running.value.filter((x) => x.refId === refId)) stopInstance(r.iid, fade)
  }

  // ---------- cart (instant jingles) — own bus / output ----------
  function fireCart(slot: CartSlot) {
    if (!slot.file) return
    const existing = running.value.filter((r) => r.refId === slot.id)
    if (existing.length && slot.mode === 'toggle') {
      existing.forEach((r) => stopInstance(r.iid, slot.fadeOut))
      return
    }
    if (existing.length && slot.mode === 'restart') existing.forEach((r) => stopInstance(r.iid, 0))
    audioEngine().unlock()
    const iid = uid()
    const run: RunningCue = reactive({
      iid,
      source: 'cart',
      refId: slot.id,
      number: slot.hotkey,
      name: slot.label || slot.fileName,
      color: slot.color,
      type: 'cart',
      state: 'running',
      elapsed: 0,
      duration: slot.fileDuration,
      prewaitElapsed: 0,
      prewaitDuration: 0,
      loop: slot.loop,
      seekable: true,
    })
    const voice = audioEngine()
      .bus('cart')
      .createVoice({ ...voiceOptsFor(slot), fadeOut: 0 })
    voice.onError = (m) => notify(t('err.cart', { name: run.name, msg: m }))
    voice.onEnded = () => remove(iid)
    controls.set(iid, { handle: voice, prewait: null })
    running.value.push(run)
    voice.start().catch((e) => {
      notify(t('err.cart', { name: run.name, msg: String((e as Error).message ?? e) }))
      remove(iid)
    })
  }

  /** audition a cue without affecting the playhead or the list */
  function preview(cue: Cue) {
    fire({ ...cue, preWait: 0, continueMode: 'none' } as Cue, 'preview')
  }

  // ---------- tick loop ----------
  setInterval(() => {
    for (const r of running.value) {
      const ctl = controls.get(r.iid)
      if (!ctl) continue
      if (ctl.prewait) r.prewaitElapsed = ctl.prewait.elapsed
      if (ctl.handle) {
        ctl.handle.tick()
        r.elapsed = ctl.handle.elapsed
        const d = ctl.handle.duration
        if (d > 0) r.duration = d
      }
    }
  }, 33)

  // ---------- bus routing ----------
  for (const id of ['queue', 'cart'] as BusId[]) {
    watch(
      () => settings.value.buses[id].volume,
      (v) => audioEngine().bus(id).setVolume(v),
      { immediate: true },
    )
    watch(
      () => settings.value.buses[id].deviceId,
      async (dev) => {
        if (!(await audioEngine().bus(id).setDevice(dev)) && dev) notify(t('err.device', { bus: t(id === 'queue' ? 'bus.queue' : 'bus.cart') }), 'info')
      },
      { immediate: true },
    )
  }
  // the sound of window videos follows the queue bus (device + volume)
  watch(
    () => [settings.value.buses.queue.deviceId, settings.value.buses.queue.volume] as const,
    ([sinkId, volumeDb]) => videoBridge().post({ t: 'bus', sinkId, volumeDb }),
    { immediate: true },
  )

  return {
    running,
    runningByRef,
    toasts,
    allPaused,
    notify,
    fire,
    go,
    stopAll,
    stopInstance,
    stopRef,
    pauseInstance,
    resumeInstance,
    togglePauseInstance,
    seekInstance,
    nudgeInstance,
    pauseAll,
    resumeAll,
    togglePauseAll,
    fireCart,
    preview,
  }
})
