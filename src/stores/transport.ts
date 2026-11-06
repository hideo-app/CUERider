import { defineStore } from 'pinia'
import { computed, reactive, ref, watch } from 'vue'
import type { BusId, Cue, CueList, MediaCue, TransitionMode } from '../types'
import { isGroupCue, isMediaCue } from '../types'
import { uid } from '../utils/format'
import { mediaUrl } from '../platform'
import { audioEngine } from '../engine/audioEngine'
import { videoBridge, VideoProxy } from '../engine/videoBridge'
import { TimerHandle, type Handle } from '../engine/handle'
import type { VoiceOptions } from '../engine/mediaVoice'
import { BUFFER_MAX_SECONDS } from '../engine/bufferVoice'
import { Runtime, type Instance, type MediaStartOptions } from '../engine/runtime/runtime'
import { isSkipped, playheadAfterGo } from '../model/tree'
import { useShowStore } from './show'
import { sendNetworkCue } from '../engine/oscControl'
import { t, type MessageKey } from '../i18n'

export type { Instance as RunningCue } from '../engine/runtime/runtime'

export interface Toast {
  id: string
  text: string
  kind: 'error' | 'info'
}

export const TRANSITION_MODES: TransitionMode[] = ['crossfade', 'fadeout', 'cut', 'overlap']
export function transitionLabel(m: TransitionMode): string {
  return t(`transition.${m}` as MessageKey)
}

/** output bus for a media cue */
export function busOf(cue: MediaCue, list: CueList | null): BusId {
  if (cue.bus !== 'auto') return cue.bus
  return list?.kind === 'cart' ? 'cart' : 'queue'
}

export const useTransportStore = defineStore('transport', () => {
  const showStore = useShowStore()
  const toasts = ref<Toast[]>([])
  const version = ref(0)
  let lastGo = 0
  let lastPanic = 0
  let lastSelectedPanic = 0

  const settings = computed(() => showStore.show.settings)

  function notify(text: string, kind: Toast['kind'] = 'error') {
    const toast = { id: uid(), text, kind }
    toasts.value.push(toast)
    setTimeout(() => (toasts.value = toasts.value.filter((x) => x.id !== toast.id)), 6000)
  }

  function cueMsg(cue: Cue, msg: string) {
    return t('err.cue', { n: cue.number, name: cue.name, msg })
  }

  function voiceOpts(cue: MediaCue, o: MediaStartOptions): VoiceOptions {
    return {
      url: mediaUrl(cue.file),
      volumeDb: cue.volume,
      trimDb: cue.trim,
      startAt: cue.startAt,
      endAt: cue.endAt,
      fadeIn: o.fadeIn,
      fadeOut: cue.fadeOut,
      loop: cue.playCount === 0,
      playCount: cue.playCount,
      slices: cue.slices,
      firstSlicePlayCount: cue.firstSlicePlayCount,
      rate: cue.rate,
      preservePitch: cue.preservePitch,
      pan: cue.pan,
      offset: o.offset,
    }
  }

  /** loops / slices on a file that fits in memory → sample-accurate engine */
  function wantsBuffer(cue: MediaCue): boolean {
    const loops = cue.playCount !== 1 || cue.slices.length > 0
    return loops && cue.fileDuration > 0 && cue.fileDuration <= BUFFER_MAX_SECONDS && !(cue.preservePitch && cue.rate !== 1)
  }

  const runtime = new Runtime({
    findCue: (id) => showStore.cueById(id),
    listOf: (id) => showStore.listOfCue(id),
    isArmed: (c) => showStore.isArmed(c),
    targetOf: (c) => showStore.targetOf(c),
    settings: () => settings.value,
    createHandle(cue, iid, o): Handle {
      switch (cue.type) {
        case 'audio': {
          if (!cue.file) throw new Error(t('err.noAudioFile', { n: cue.number }))
          const bus = audioEngine().bus(busOf(cue, showStore.listOfCue(cue.id)))
          const v = wantsBuffer(cue) ? bus.createBufferVoice(voiceOpts(cue, o)) : bus.createVoice(voiceOpts(cue, o))
          v.onError = (m) => notify(cueMsg(cue, m))
          return v
        }
        case 'video': {
          if (!cue.file) throw new Error(t('err.noVideoFile', { n: cue.number }))
          const { url: _url, ...opts } = voiceOpts(cue, o)
          const p = new VideoProxy(iid, cue.target, cue.file, opts, cue.fit, cue.holdLastFrame, cue.fileDuration, cue.opacity)
          p.onError = (m) => notify(cueMsg(cue, m))
          return p
        }
        case 'text':
          // rendered by the output (phase 6); placeholder keeps the timing
          return new TimerHandle(cue.duration > 0 ? cue.duration : Infinity)
        default:
          return new TimerHandle(0)
      }
    },
    setArm: (id, armed) => (showStore.armOverride[id] = armed),
    setTarget: (id, target) => (showStore.targetOverride[id] = target),
    setPlayhead: (list, id) => {
      showStore.setPlayhead(id, list)
      if (list.id === showStore.activeList.id) showStore.selectedIds = [id]
    },
    sendNetwork: (cue) => {
      if (cue.type === 'network') sendNetworkCue(cue).catch((e) => notify(cueMsg(cue, String((e as Error).message ?? e))))
    },
    played: (cue) => {
      if (settings.value.autoRemovePlayed && showStore.listOfCue(cue.id)?.kind === 'list') showStore.removeCue(cue.id)
    },
    notify: (msg, cue) => {
      const text = msg === 'fade-no-target' ? t('err.fadeNoTarget', { n: cue?.number ?? '' }) : cue ? cueMsg(cue, msg) : msg
      notify(text, msg === 'fade-no-target' ? 'info' : 'error')
    },
    track: (o) => reactive(o) as typeof o,
  })
  runtime.onChange = () => version.value++

  /** running instances (reactive) */
  const running = computed<Instance[]>(() => {
    void version.value
    const list = [...runtime.instances]
    return settings.value.activeNewestFirst ? list.reverse() : list
  })

  /** cueId → most recent instance (for list highlighting) */
  const runningByRef = computed(() => {
    const m = new Map<string, Instance>()
    for (const r of running.value) m.set(r.cueId, r)
    return m
  })

  const allPaused = ref(false)

  function isLoaded(cueId: string): boolean {
    void version.value
    return runtime.loaded.has(cueId)
  }

  // ---------------------------------------------------------------- GO & triggers
  /** GO: start the standby cue and move the playhead past its sequence */
  function go() {
    const now = performance.now()
    if (now - lastGo < settings.value.goLockMs) return
    lastGo = now
    audioEngine().unlock()
    const list = showStore.activeList
    if (list.kind === 'cart') {
      // carts have no playhead: GO previews the selection (QLab)
      previewSelected()
      return
    }
    const cue = showStore.playheadCue
    if (!cue) return
    if (allPaused.value) resumeAll()
    const next = playheadAfterGo(list.cues, cue.id)
    if (isGroupCue(cue) && cue.mode === 'startFirstEnter') {
      const first = cue.children.find((c) => !isSkipped(c))
      if (first) runtime.trigger(first, 'go')
    } else runtime.trigger(cue, 'go')
    showStore.setPlayhead(next?.id ?? null, list)
    if (next) showStore.selectedIds = [next.id]
  }

  /** start a cue directly (hotkey, MIDI, OSC, wall clock, cart click) */
  function triggerCue(cue: Cue) {
    audioEngine().unlock()
    runtime.trigger(cue, 'trigger')
  }

  function releaseCue(cue: Cue) {
    runtime.release(cue)
  }

  function preview(cue: Cue) {
    audioEngine().unlock()
    runtime.trigger(cue, 'preview')
  }

  function selectedCues(): Cue[] {
    return showStore.selectedIds.map((id) => showStore.cueById(id)).filter((c): c is Cue => !!c)
  }

  function previewSelected() {
    for (const c of selectedCues()) preview(c)
  }

  /** L: load the selected cue and stand by on it */
  function loadSelected() {
    const c = selectedCues()[0]
    if (!c) return
    if (isMediaCue(c)) runtime.load(c, 0)
    showStore.setPlayhead(c.id)
  }

  function loadToTime(cueId: string, time: number) {
    const c = showStore.cueById(cueId)
    if (!c) return
    runtime.load(c, time)
    showStore.setPlayhead(c.id)
  }

  // ---------------------------------------------------------------- stop / pause
  /** Esc: fade out everything; a second press during the fade stops immediately */
  function panic() {
    const now = performance.now()
    const fade = now - lastPanic < Math.max(1000, settings.value.panicFade * 1000) ? 0 : settings.value.panicFade
    lastPanic = now
    runtime.panic(fade)
    allPaused.value = false
    if (fade === 0) videoBridge().post({ t: 'clear' })
  }

  /** S: panic the selected cues (double tap = hard stop) */
  function panicSelected() {
    const now = performance.now()
    const fade = now - lastSelectedPanic < 1000 ? 0 : settings.value.panicFade
    lastSelectedPanic = now
    for (const c of selectedCues()) runtime.stopCue(c.id, fade)
  }

  /** P: pause / resume the selected cues */
  function togglePauseSelected() {
    for (const c of selectedCues()) for (const i of runtime.running(c.id)) runtime.togglePause(i.iid)
  }

  function pauseAll() {
    allPaused.value = true
    runtime.pauseAll()
  }
  function resumeAll() {
    allPaused.value = false
    runtime.resumeAll()
  }
  function togglePauseAll() {
    if (allPaused.value) resumeAll()
    else pauseAll()
  }

  function stopInstance(iid: string, fade = 0) {
    runtime.stop(iid, fade)
  }
  function togglePauseInstance(iid: string) {
    runtime.togglePause(iid)
  }
  function seekInstance(iid: string, time: number) {
    runtime.seek(iid, time)
  }
  function nudgeInstance(iid: string, delta: number) {
    const i = runtime.instances.find((x) => x.iid === iid)
    if (i) runtime.seek(iid, i.elapsed + delta)
  }
  function stopRef(cueId: string, fade = 0) {
    runtime.stopCue(cueId, fade)
  }

  /** Reset workspace: hard stop, forget temporary changes, playheads to the top */
  function resetWorkspace() {
    runtime.resetAll()
    allPaused.value = false
    videoBridge().post({ t: 'clear' })
    showStore.resetRuntimeOverrides()
    for (const l of showStore.lists) {
      l.playheadId = null
      showStore.fixPlayhead(l)
    }
  }

  // ---------------------------------------------------------------- tick loop
  setInterval(() => runtime.tick(), 33)

  // ---------------------------------------------------------------- bus routing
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
    runtime,
    running,
    runningByRef,
    toasts,
    allPaused,
    notify,
    isLoaded,
    go,
    triggerCue,
    releaseCue,
    preview,
    previewSelected,
    loadSelected,
    loadToTime,
    panic,
    panicSelected,
    togglePauseSelected,
    pauseAll,
    resumeAll,
    togglePauseAll,
    stopInstance,
    togglePauseInstance,
    seekInstance,
    nudgeInstance,
    stopRef,
    resetWorkspace,
  }
})
