import { defineStore } from 'pinia'
import { computed, reactive, ref, watch } from 'vue'
import type { BusId, Cue, CueList, FxSlot, MediaCue, MicCue, TimecodeCue, TransitionMode, VideoCue } from '../types'
import { isWebTarget, busEnabled, outputEnabled, mediaEnd, mediaLength, busIds, isGroupCue, isMediaCue, patchOf, resolveBus, VIRTUAL_DEVICE, type AudioPatch, type ShowSettings, resolveVideoTarget } from '../types'
import type { CueRouting } from '../model/matrix'
import { uid } from '../utils/format'
import { asrunAppend, isTauri, mediaUrl, tauriInvoke } from '../platform'
import { dayKey, localIso, type AsRunRecord } from '../model/asrun'
import { audioEngine, keepPreloaded, listOutputDevices, preloadAudio, type AudioBus, type EngineBusId } from '../engine/audioEngine'
import { InputVoice, nativeAudio, NativeVoice, planOf,
 type LiveVoice, type NativeConfig, type PrepareItem } from '../engine/nativeAudio'
import { keepsPitchAtRate, playsNative } from '../model/engineChoice'
import { elapsedNow, parentsFirst, readLiveState, restartOffset, writeLiveState, type LiveKind, type SavedInstance } from '../engine/liveState'
import { videoBridge, VideoProxy, type VideoAudio } from '../engine/videoBridge'
import { TimerHandle, type FadeSpec, type Handle } from '../engine/handle'
import { fx as fxStore, fxResend, fxSet, onFxEvent } from '../engine/effects'
import type { VoiceOptions } from '../engine/mediaVoice'
import { BUFFER_MAX_SECONDS, preloadBuffer } from '../engine/bufferVoice'
import { GroupHandle, Runtime, type Instance, type MediaStartOptions } from '../engine/runtime/runtime'
import { isSkipped, locate, playheadAfterGo, walk } from '../model/tree'
import { useShowStore } from './show'
import { ImageProxy, TextProxy } from '../engine/textProxy'
import { cleanEnvelope } from '../model/envelope'
import { isImageFile } from '../utils/format'
import { sendNetworkCue } from '../engine/oscControl'
import { midiCueBytes, midiOutput, sendMidiBytes } from '../engine/midi'
import { MidiFileHandle } from '../engine/midiFilePlayer'
import { LtcGenerator, MtcGenerator, TimecodeHandle } from '../engine/timecodeOut'
import { t, type MessageKey } from '../i18n'
import { logMessage } from '../engine/appLog'

export type { Instance as RunningCue } from '../engine/runtime/runtime'

/** progress bar fraction of a running instance (pre-wait has its own bar) */
export function instanceProgress(r: Instance): number {
  if (r.state === 'prewait') return r.prewaitDuration ? r.prewaitElapsed / r.prewaitDuration : 0
  return r.duration ? Math.min(1, r.elapsed / r.duration) : 0
}

export interface Toast {
  id: string
  text: string
  kind: 'error' | 'info'
}

export function transitionLabel(m: TransitionMode): string {
  return t(`transition.${m}` as MessageKey)
}

/**
 * output bus for a media cue ('embed' only applies to videos on OBS); a bus the show no
 * longer has (removed, or pasted from another show) falls back to the list's, then the default
 */
export function busOf(cue: MediaCue, list: CueList | null, settings: Pick<ShowSettings, 'buses'>): BusId {
  return resolveBus(cue.bus, list, settings)
}

/** a video on OBS keeps its sound inside OBS unless a bus is picked explicitly */
function videoKeepsSoundInObs(cue: MediaCue): boolean {
  return cue.bus === 'auto' || cue.bus === 'embed'
}

/** where a video cue goes right now: picture output and sound route */
function videoRoute(cue: VideoCue, list: CueList | null, settings: Pick<ShowSettings, 'buses' | 'windowOutputs' | 'ndiOutputs' | 'obsOutputs' | 'webOutputs' | 'videoTarget'>) {
  const target = resolveVideoTarget(cue.target, list, settings)
  const bus = busOf(cue, list, settings)
  // The sound of a video on a bus always plays HERE, in the main window, on that bus; the
  // output (window or OBS) only shows the picture, muted. Opening, closing or hiding the
  // output window never touches the sound, and the picture is kept in step with it
  // (VideoProxy.resyncPicture). Only an OBS video set to "inside OBS" keeps its sound there.
  const separate = !isWebTarget(target, settings) || !videoKeepsSoundInObs(cue)
  const audio: VideoAudio = separate ? 'none' : 'embed'
  return { target, bus, separate, audio, key: `${target}|${audio}|${separate ? bus : ''}` }
}

export const useTransportStore = defineStore('transport', () => {
  const showStore = useShowStore()
  const toasts = ref<Toast[]>([])
  const version = ref(0)
  let lastGo = 0
  /** bumped each time GO actually fires something (drives the GO button flash) */
  const goCount = ref(0)
  let lastPanic = 0
  let lastSelectedPanic = 0

  const settings = computed(() => showStore.show.settings)

  function notify(text: string, kind: Toast['kind'] = 'error') {
    // every message stays in the program's log, after its toast is gone
    logMessage(kind, text)
    const toast = { id: uid(), text, kind }
    toasts.value.push(toast)
    setTimeout(() => (toasts.value = toasts.value.filter((x) => x.id !== toast.id)), 6000)
  }

  function cueMsg(cue: Cue, msg: string) {
    return t('err.cue', { n: cue.number, name: cue.name, msg })
  }

  /** cue outputs of a bus: those of its audio patch */
  function outputsOf(bus: EngineBusId): number {
    return patchOf(settings.value, bus)?.outputs ?? 2
  }

  function routingFor(cue: MediaCue, bus: EngineBusId): CueRouting {
    return { fileChannels: cue.fileChannels, matrix: cue.matrix, outLevels: cue.outLevels, outputs: outputsOf(bus) }
  }

  // ---------------------------------------------------------------- Mic cues
  /** the bus a Mic cue plays on (previews on the preview output when there is one) */
  function micBus(cue: MicCue, preview: boolean): EngineBusId {
    if (preview && settings.value.audition.enabled) return 'audition'
    return resolveBus(cue.bus, showStore.listOfCue(cue.id), settings.value)
  }

  /** what an input voice needs: its level and its matrix (input channels × the bus's outputs) */
  function micOpts(cue: MicCue, o: MediaStartOptions, bus: EngineBusId): VoiceOptions {
    const input = settings.value.inputs.find((i) => i.id === cue.input)
    return {
      url: '',
      volumeDb: cue.volume,
      trimDb: 0,
      startAt: 0,
      endAt: 0,
      fadeIn: o.fadeIn,
      fadeOut: cue.fadeOut,
      playCount: 1,
      pan: cue.pan,
      routing: { fileChannels: input?.channels.length ?? 1, matrix: cue.matrix, outLevels: cue.outLevels, outputs: outputsOf(bus) },
      effects: cue.effects ?? [],
      fxOwner: `cue:${cue.id}`,
    }
  }

  function voiceOpts(cue: MediaCue, o: MediaStartOptions, bus: EngineBusId): VoiceOptions {
    return {
      url: mediaUrl(cue.file),
      volumeDb: cue.volume,
      trimDb: cue.trim,
      startAt: cue.startAt,
      endAt: cue.endAt,
      fadeIn: o.fadeIn,
      fadeOut: cue.fadeOut,
      playCount: cue.playCount,
      slices: cue.slices,
      firstSlicePlayCount: cue.firstSlicePlayCount,
      rate: cue.rate,
      preservePitch: cue.preservePitch,
      pan: cue.pan,
      offset: o.offset,
      fadePicture: cue.type === 'video' && cue.fadePicture,
      routing: routingFor(cue, bus),
      effects: cue.effects ?? [],
      fxOwner: `cue:${cue.id}`,
      envelope: cleanEnvelope(cue.envelope),
    }
  }

  /** loops / slices on a file that fits in memory → sample-accurate engine */
  function wantsBuffer(cue: MediaCue): boolean {
    const loops = cue.playCount !== 1 || cue.slices.length > 0
    return loops && cue.fileDuration > 0 && cue.fileDuration <= BUFFER_MAX_SECONDS && !keepsPitchAtRate(cue)
  }

  /**
   * audio cues the native engine plays: every local file, loops and slices included.
   * A rate change that keeps the pitch needs the media element (Web Audio engine).
   */
  function wantsNative(cue: MediaCue): boolean {
    return cue.type === 'audio' && playsNative(cue, nativeAudio().available)
  }

  /**
   * the sound of a video played here on a bus: through the native engine when it can read
   * the file, else Web Audio (other containers, rate changes that keep the pitch)
   */
  function videoSound(bus: EngineBusId, cue: VideoCue, opts: VoiceOptions, tag: string): Handle {
    if (!playsNative(cue, nativeAudio().available)) return audioEngine().bus(bus).createVoice(opts)
    const nv = new NativeVoice(bus, cue.file, opts, cue.fileDuration)
    nv.tag = tag
    return nv
  }

  /** how long a media cue on a bus that is off keeps its timing (loops: until stopped) */
  function silentLength(cue: MediaCue): number {
    const passes = cue.playCount === 0 ? Infinity : Math.max(1, cue.playCount || 1)
    return (mediaLength(cue) / (cue.rate || 1)) * passes
  }
  function silentFor(cue: MediaCue): Handle {
    return new TimerHandle(silentLength(cue))
  }

  /** a preview plays on the preview output when there is one, never on air */
  function audioBusFor(cue: MediaCue, preview: boolean): EngineBusId {
    return preview && settings.value.audition.enabled ? 'audition' : busOf(cue, showStore.listOfCue(cue.id), settings.value)
  }

  /** a Timecode cue's generator and clock; `ltcVoice`: the LTC voice an earlier page started */
  function timecodeHandle(cue: TimecodeCue, iid: string, ltcVoice?: number): TimecodeHandle {
    if (cue.mode === 'ltc') {
      const bus = resolveBus(cue.bus, showStore.listOfCue(cue.id), settings.value)
      if (!nativeAudio().available) throw new Error(t('tc.ltcDesktop'))
      const gen = new LtcGenerator(cue.fps, bus, cue.level, (m) => notify(cueMsg(cue, m)), iid)
      if (ltcVoice !== undefined) gen.attach(ltcVoice)
      return new TimecodeHandle(cue, gen)
    }
    let out: MIDIOutput | null = null
    const gen = new MtcGenerator(
      cue.fps,
      (bytes, at) => out?.send(bytes, at > 0 ? at : undefined),
      () => (out as (MIDIOutput & { clear?: () => void }) | null)?.clear?.(),
      async () => {
        out = await midiOutput(cue.outputId || settings.value.midi.outputId)
      },
    )
    return new TimecodeHandle(cue, gen)
  }

  // ---------------------------------------------------------------- as-run log
  /** instance → day file of its start record (the end goes to the same file) */
  const asrunDayOf = new Map<string, string>()
  /** bumped after every write: the log window refreshes */
  const asrunVersion = ref(0)
  let asrunChain: Promise<void> = Promise.resolve()
  let asrunFailing = false
  function logAsRun(day: string, r: AsRunRecord) {
    const line = JSON.stringify(r)
    asrunChain = asrunChain.then(async () => {
      try {
        await asrunAppend(day, line)
        asrunFailing = false
        asrunVersion.value++
      } catch (e) {
        if (!asrunFailing) notify(t('asrun.writeFailed', { error: String((e as Error)?.message ?? e) }))
        asrunFailing = true
      }
    })
  }

  /** playing video instances, to reroute them live */
  const liveVideos = new Map<string, { cueId: string; proxy: VideoProxy; o: MediaStartOptions; key: string }>()

  const runtime = new Runtime({
    findCue: (id) => showStore.cueById(id),
    listOf: (id) => showStore.listOfCue(id),
    isArmed: (c) => showStore.isArmed(c),
    targetOf: (c) => showStore.targetOf(c),
    videoTargetOf: (c) => showStore.videoTargetOf(c),
    settings: () => settings.value,
    createHandle(cue, iid, o): Handle {
      switch (cue.type) {
        case 'audio': {
          if (!cue.file) throw new Error(t('err.noAudioFile', { n: cue.number }))
          const busId = audioBusFor(cue, o.preview)
          // audio bus off: the cue keeps its timing, silent
          if (busId !== 'audition' && !busEnabled(settings.value, busId)) return silentFor(cue)
          if (wantsNative(cue)) {
            const nv = new NativeVoice(busId, cue.file, voiceOpts(cue, o, busId), cue.fileDuration)
            // a reloaded page finds the voice by its instance
            nv.tag = iid
            nv.onError = (m) => notify(cueMsg(cue, m))
            return nv
          }
          const bus = audioEngine().bus(busId)
          const v = wantsBuffer(cue) ? bus.createBufferVoice(voiceOpts(cue, o, busId)) : bus.createVoice(voiceOpts(cue, o, busId))
          v.onError = (m) => notify(cueMsg(cue, m))
          return v
        }
        case 'video': {
          if (!cue.file) throw new Error(t('err.noVideoFile', { n: cue.number }))
          const route = videoRoute(cue, showStore.listOfCue(cue.id), settings.value)
          // a still picture: shown like a title (no sound, no media clock)
          if (isImageFile(cue.file)) {
            if (!outputEnabled(settings.value, route.target)) return new TimerHandle(cue.endAt > 0 ? cue.endAt : Infinity)
            const ip = new ImageProxy(iid, { ...cue, target: route.target }, o.fadeIn)
            ip.onNotice = (m) => notify(cueMsg(cue, m), 'info')
            ip.onError = (m) => notify(cueMsg(cue, m))
            return ip
          }
          const { url: _url, ...opts } = voiceOpts(cue, o, route.bus)
          const soundOn = busEnabled(settings.value, route.bus)
          // video bus off: no picture; the sound (if its bus is on) or the timing only
          if (!outputEnabled(settings.value, route.target)) return soundOn ? videoSound(route.bus, cue, voiceOpts(cue, o, route.bus), iid) : silentFor(cue)
          const companion = route.separate && soundOn ? videoSound(route.bus, cue, voiceOpts(cue, o, route.bus), `${iid}:sound`) : null
          const p = new VideoProxy(iid, route.target, cue.file, opts, cue.fit, cue.holdLastFrame, cue.fileDuration, cue.opacity, route.audio, companion, cue.geometry)
          p.onError = (m) => notify(cueMsg(cue, m))
          p.onNotice = (m) => notify(cueMsg(cue, m), 'info')
          liveVideos.set(iid, { cueId: cue.id, proxy: p, o, key: route.key })
          return p
        }
        case 'mic': {
          if (!nativeAudio().available) throw new Error(t('err.micDesktop'))
          const input = settings.value.inputs.find((i) => i.id === cue.input)
          if (!input) throw new Error(t('err.noInput', { n: cue.number }))
          const busId = micBus(cue, o.preview)
          // bus or input off: the cue keeps its timing, silent
          if ((busId !== 'audition' && !busEnabled(settings.value, busId)) || input.enabled === false) return new TimerHandle(cue.duration > 0 ? cue.duration : Infinity)
          const v = new InputVoice(busId, cue.input, micOpts(cue, o, busId), cue.duration, cue.fadeOut)
          v.tag = iid
          v.onError = (m) => notify(cueMsg(cue, m))
          return v
        }
        case 'text':
          // video bus off: the text's timing only
          if (!outputEnabled(settings.value, showStore.videoTargetOf(cue))) return new TimerHandle(cue.duration > 0 ? cue.duration : Infinity)
          const tp = new TextProxy(iid, { ...cue, target: showStore.videoTargetOf(cue) }, o.fadeIn)
          tp.onNotice = (m) => notify(cueMsg(cue, m), 'info')
          return tp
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
    sendMidi: (cue, phase) => {
      if (cue.type !== 'midi') return
      sendMidiBytes(cue.outputId || settings.value.midi.outputId, midiCueBytes(cue, phase === 'off')).catch((e) =>
        notify(cueMsg(cue, String((e as Error).message ?? e))),
      )
    },
    timecode: (cue, iid) => timecodeHandle(cue, iid),
    midiFile: (cue) => {
      const h = new MidiFileHandle(
        () => fetch(mediaUrl(cue.file)).then((r) => (r.ok ? r.arrayBuffer() : Promise.reject(new Error(t('err.midiFile'))))),
        () => midiOutput(cue.outputId || settings.value.midi.outputId),
        cue.fileDuration,
      )
      return h
    },
    played: (cue) => {
      if (settings.value.autoRemovePlayed && showStore.listOfCue(cue.id)?.kind === 'list') showStore.removeCue(cue.id)
    },
    notify: (msg, cue) => {
      const text = msg === 'fade-no-target' ? t('err.fadeNoTarget', { n: cue?.number ?? '' }) : cue ? cueMsg(cue, msg) : msg
      notify(text, msg === 'fade-no-target' ? 'info' : 'error')
    },
    track: (o) => reactive(o) as typeof o,
    fadeChainFx: (owner, list, spec) => fadeChainFx(owner, list, spec),
    onAir: (inst, cue) => {
      const now = new Date()
      const day = dayKey(now)
      asrunDayOf.set(inst.iid, day)
      const media = isMediaCue(cue)
      logAsRun(day, {
        k: 'start',
        id: inst.iid,
        t: localIso(now),
        number: cue.number,
        name: cue.name,
        type: cue.type,
        file: media ? cue.file : '',
        fileName: media ? cue.fileName : cue.type === 'text' ? cue.text.split(/\r?\n/)[0] : '',
        ...(media && cue.webSource ? { source: cue.webSource.url } : {}),
        list: showStore.listOfCue(cue.id)?.name ?? '',
        show: showStore.show.name,
      })
    },
    offAir: (inst, stopped) => {
      const day = asrunDayOf.get(inst.iid)
      if (!day) return
      asrunDayOf.delete(inst.iid)
      logAsRun(day, { k: 'end', id: inst.iid, t: localIso(new Date()), played: Math.round(inst.elapsed * 10) / 10, how: stopped ? 'stop' : 'end' })
    },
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
    void version.value
    const m = new Map<string, Instance>()
    for (const r of runtime.instances) m.set(r.cueId, r)
    return m
  })

  /** pause-all state lives in the runtime; `version` makes it reactive */
  const allPaused = computed(() => (void version.value, runtime.paused))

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
      goCount.value++
      return
    }
    const cue = showStore.playheadCue
    if (!cue) return
    goCount.value++
    if (allPaused.value) resumeAll()
    const next = playheadAfterGo(list.cues, cue.id)
    if (isGroupCue(cue) && cue.mode === 'startFirstEnter') {
      const first = cue.children.find((c) => !isSkipped(c))
      if (first) runtime.trigger(first, 'go')
    } else runtime.trigger(cue, 'go')
    showStore.setPlayhead(next?.id ?? null, list)
    if (next) showStore.selectedIds = [next.id]
  }

  /** double-click on a row: the playhead goes to that cue and GO fires from there */
  function goFrom(cueId: string) {
    const list = showStore.listOfCue(cueId)
    if (!list || list.kind === 'cart') return
    showStore.setPlayhead(cueId, list)
    go()
  }

  /** start a cue directly (hotkey, MIDI, OSC, wall clock, cart click) */
  function triggerCue(cue: Cue) {
    audioEngine().unlock()
    runtime.trigger(cue, 'trigger')
  }

  /** as triggerCue, from something that will also be released (releaseCue): held, a cart pad loops */
  function pressCue(cue: Cue) {
    audioEngine().unlock()
    runtime.press(cue)
  }

  /** as pressCue, where no release will come: never a hold */
  function tapCue(cue: Cue) {
    audioEngine().unlock()
    runtime.tap(cue)
  }

  function releaseCue(cue: Cue) {
    runtime.release(cue)
  }

  /** put a cue on air in loop, starting it if it is not playing (OSC, the remote's held pads) */
  function loopCue(cue: Cue) {
    audioEngine().unlock()
    runtime.loopCue(cue, true)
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
    for (const c of selectedCues()) runtime.togglePauseCue(c.id)
  }

  function pauseAll() {
    runtime.pauseAll()
  }
  function resumeAll() {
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
    videoBridge().post({ t: 'clear' })
    showStore.resetRuntimeOverrides()
    for (const l of showStore.lists) {
      l.playheadId = null
      showStore.fixPlayhead(l)
    }
  }

  // ---------------------------------------------------------------- page reload
  // The native engine, the output windows and the web outputs outlive the page. What is on
  // air is kept in sessionStorage; after a reload `resume` takes it over (same instances,
  // the sound never stops) instead of leaving it out of reach.

  /** how an instance plays (what a new page needs to get it back) */
  function kindOf(h: Handle | null, cue: Cue): LiveKind {
    if (!h) return 'prewait'
    if (h instanceof GroupHandle) return 'group'
    if (h instanceof NativeVoice) return 'native'
    if (h instanceof VideoProxy) return 'video'
    if (h instanceof TextProxy) return 'text'
    if (h instanceof TimecodeHandle) return 'timecode'
    if (h instanceof TimerHandle) return 'timer'
    return isMediaCue(cue) ? 'web' : 'timer'
  }

  /** set once `resume` has run: before that the saved state must not be overwritten */
  let resumed = false

  /** nothing on air and the same overrides as the last write: the 250 ms tick writes nothing */
  let idleSaved = ''
  function saveLive(force = false) {
    if (!resumed) return
    const instances: SavedInstance[] = []
    for (const i of runtime.instances) {
      if (i.state === 'stopping') continue
      const cue = showStore.cueById(i.cueId)
      if (!cue) continue
      const h = runtime.handleOf(i.iid)
      const kind = kindOf(h, cue)
      instances.push({
        iid: i.iid,
        cueId: i.cueId,
        parentIid: i.parentIid,
        kind,
        preview: i.preview,
        paused: i.state === 'paused',
        elapsed: kind === 'prewait' ? i.prewaitElapsed : (h?.elapsed ?? i.elapsed),
        postWaitLeft: runtime.postWaitLeft(i.iid),
        playlist: kind === 'group' ? runtime.playlistState(i.iid) : undefined,
        video: h instanceof VideoProxy ? h.liveState() : undefined,
        opacity: h instanceof TextProxy ? h.currentOpacity : undefined,
        geometry: h instanceof TextProxy ? h.currentGeometry : undefined,
        asrunDay: asrunDayOf.get(i.iid),
        heldLoop: i.heldLoop || undefined,
      })
    }
    if (!instances.length) {
      const idle = JSON.stringify([runtime.paused, showStore.armOverride, showStore.targetOverride])
      if (!force && idle === idleSaved) return
      idleSaved = idle
    } else idleSaved = ''
    writeLiveState({
      v: 1,
      savedAt: Date.now(),
      pausedAll: runtime.paused,
      armOverride: { ...showStore.armOverride },
      targetOverride: { ...showStore.targetOverride },
      instances,
    })
  }
  setInterval(() => saveLive(), 250)
  if (typeof window !== 'undefined') window.addEventListener('pagehide', () => saveLive(true))

  /** one saved instance back in the runtime; false = it is gone (ended while the page was away) */
  async function adoptOne(s: SavedInstance, cue: Cue, elapsed: number, live: LiveVoice[], outputs: Record<string, Set<string>>, keepVoices: Set<number>, keepItems: Set<string>): Promise<boolean> {
    // put in loop by its pad: it carries on looped
    if (s.heldLoop && isMediaCue(cue)) cue = { ...cue, playCount: 0 }
    const voice = (tag: string) => live.find((v) => v.tag === tag)
    const base = { cue, iid: s.iid, parentIid: s.parentIid, paused: s.paused, preview: s.preview, onAir: !!s.asrunDay, postWaitLeft: s.postWaitLeft, heldLoop: s.heldLoop }
    const o: MediaStartOptions = { fadeIn: 0, offset: 0, preview: s.preview }
    let handle: Handle
    let at = elapsed
    switch (s.kind) {
      case 'prewait':
        return !!runtime.adopt({ ...base, handle: null, elapsed: 0, prewait: elapsed })
      case 'group':
        return !!runtime.adopt({ ...base, handle: null, elapsed, playlist: s.playlist })
      case 'native': {
        // still in the engine, or it ended while the page was away
        const v = voice(s.iid)
        if (v && cue.type === 'mic') {
          keepVoices.add(v.id)
          const iv = new InputVoice(v.bus, cue.input, micOpts(cue, o, v.bus), cue.duration, cue.fadeOut, v.id)
          iv.tag = s.iid
          iv.onError = (m) => notify(cueMsg(cue, m))
          await iv.attach(v)
          handle = iv
          at = v.elapsed
          break
        }
        if (!v || !isMediaCue(cue)) return false
        keepVoices.add(v.id)
        const nv = new NativeVoice(v.bus, cue.file, voiceOpts(cue, o, v.bus), cue.fileDuration, v.id)
        nv.tag = s.iid
        nv.onError = (m) => notify(cueMsg(cue, m))
        await nv.attach(v)
        handle = nv
        at = v.elapsed
        break
      }
      case 'web': {
        // Web Audio died with the page: again from where it was (a short gap)
        if (!isMediaCue(cue) || elapsed >= silentLength(cue)) return false
        const offset = restartOffset(elapsed, cue.rate || 1, mediaEnd(cue) - cue.startAt)
        handle = runtime.handleFor(cue, s.iid, { ...o, offset })
        await handle.start()
        break
      }
      case 'video': {
        if (cue.type !== 'video') return false
        const route = videoRoute(cue, showStore.listOfCue(cue.id), settings.value)
        const onOutput = outputs[route.target]?.has(s.iid) ?? false
        const sv = voice(`${s.iid}:sound`)
        // its output is there and no longer shows it, nor plays its sound: it ended
        if (!onOutput && !sv && videoBridge().ready[route.target]) return false
        const full = voiceOpts(cue, o, route.bus)
        const { url: _url, ...opts } = full
        let companion: Handle | null = null
        if (sv) {
          keepVoices.add(sv.id)
          const nv = new NativeVoice(sv.bus, cue.file, full, cue.fileDuration, sv.id)
          nv.tag = sv.tag
          await nv.attach(sv)
          companion = nv
        } else if (route.separate && busEnabled(settings.value, route.bus)) {
          const offset = restartOffset(elapsed, cue.rate || 1, mediaEnd(cue) - cue.startAt)
          companion = videoSound(route.bus, cue, { ...full, offset, fadeIn: 0 }, `${s.iid}:sound`)
        }
        const p = new VideoProxy(s.iid, route.target, cue.file, opts, cue.fit, cue.holdLastFrame, cue.fileDuration, cue.opacity, route.audio, companion, cue.geometry)
        p.onError = (m) => notify(cueMsg(cue, m))
        p.onNotice = (m) => notify(cueMsg(cue, m), 'info')
        liveVideos.set(s.iid, { cueId: cue.id, proxy: p, o, key: route.key })
        const vs = s.video ?? { levelDb: cue.volume, opacity: cue.opacity, elapsedBase: 0, companionBase: 0, shown: false }
        if (sv) at = sv.elapsed + vs.companionBase
        p.adopt({ ...vs, elapsed: at, paused: s.paused, onOutput, companionAttached: !!sv })
        if (onOutput) keepItems.add(s.iid)
        handle = p
        break
      }
      case 'text': {
        if (cue.type === 'video' && isImageFile(cue.file)) {
          if (cue.endAt > 0 && elapsed >= cue.endAt + cue.fadeOut) return false
          const target = videoRoute(cue, showStore.listOfCue(cue.id), settings.value).target
          const ip = new ImageProxy(s.iid, { ...cue, target }, 0, elapsed)
          ip.onNotice = (m) => notify(cueMsg(cue, m), 'info')
          ip.adopt(s.opacity ?? cue.opacity, outputs[target]?.has(s.iid) ?? false, s.paused, s.geometry)
          if (outputs[target]?.has(s.iid)) keepItems.add(s.iid)
          handle = ip
          break
        }
        if (cue.type !== 'text' || (cue.duration > 0 && elapsed >= cue.duration + cue.fadeOut)) return false
        const target = showStore.videoTargetOf(cue)
        const onOutput = outputs[target]?.has(s.iid) ?? false
        const tp = new TextProxy(s.iid, { ...cue, target }, 0, elapsed)
        tp.onNotice = (m) => notify(cueMsg(cue, m), 'info')
        tp.adopt(s.opacity ?? cue.opacity, onOutput, s.paused, s.geometry)
        if (onOutput) keepItems.add(s.iid)
        handle = tp
        break
      }
      case 'timecode': {
        if (cue.type !== 'timecode' || (cue.duration > 0 && elapsed >= cue.duration)) return false
        const v = cue.mode === 'ltc' ? voice(s.iid) : undefined
        if (v) keepVoices.add(v.id)
        const th = timecodeHandle(cue, s.iid, v?.id)
        await th.adopt(elapsed, s.paused, !!v)
        handle = th
        break
      }
      case 'timer': {
        const dur =
          cue.type === 'wait' || cue.type === 'fade' ? cue.duration : cue.type === 'midi' ? (cue.duration > 0 ? cue.duration : Infinity) : isMediaCue(cue) ? silentLength(cue) : 0
        const off = cue.type === 'midi' ? () => void sendMidiBytes(cue.outputId || settings.value.midi.outputId, midiCueBytes(cue, true)).catch(() => {}) : undefined
        if (elapsed >= dur) {
          // a held MIDI note still gets its release
          off?.()
          return false
        }
        handle = new TimerHandle(dur, off, elapsed)
        await handle.start()
        break
      }
    }
    return !!runtime.adopt({ ...base, handle, elapsed: at })
  }

  /**
   * after a page reload (call once the show is loaded): takes over what the engine and the
   * outputs still play for the instances the earlier page saved; stops what nobody takes
   */
  async function resume() {
    if (resumed) return
    const saved = readLiveState()
    const now = Date.now()
    const live = nativeAudio().available ? await nativeAudio().liveVoices().catch(() => [] as LiveVoice[]) : []
    const outputs = await videoBridge().whatIsPlaying(saved ? 500 : 250)
    const keepVoices = new Set<number>()
    const keepItems = new Set<string>()
    let lost = 0
    if (saved) {
      runtime.paused = saved.pausedAll
      Object.assign(showStore.armOverride, saved.armOverride)
      Object.assign(showStore.targetOverride, saved.targetOverride)
      for (const s of parentsFirst(saved.instances)) {
        const cue = showStore.cueById(s.cueId)
        try {
          if (cue && (await adoptOne(s, cue, elapsedNow(s, saved.savedAt, now), live, outputs, keepVoices, keepItems))) {
            if (s.asrunDay) asrunDayOf.set(s.iid, s.asrunDay)
          } else if (s.kind !== 'group' && s.kind !== 'prewait') lost++
        } catch (e) {
          console.warn('resume', s.cueId, e)
          lost++
        }
      }
    }
    // what an earlier page left and nobody took over (another show, a cue removed meanwhile)
    const stopped = nativeAudio().available ? await nativeAudio().reset([...keepVoices]).catch(() => 0) : 0
    videoBridge().dropUnknown(keepItems)
    resumed = true
    saveLive()
    version.value++
    const taken = runtime.instances.length
    if (taken) notify(t('resume.taken', { n: taken }), 'info')
    if (stopped) notify(t('resume.orphans', { n: stopped }), 'info')
    else if (lost && !taken) notify(t('resume.ended', { n: lost }), 'info')
  }

  // ---------------------------------------------------------------- live video rerouting
  // changing a playing video's destination or sound output takes effect at once
  watch(
    () =>
      showStore.allCues
        .filter((c): c is VideoCue => c.type === 'video')
        .map((c) => videoRoute(c, showStore.listOfCue(c.id), settings.value).key + c.id)
        .join(','),
    () => {
      for (const [iid, v] of liveVideos) {
        if (v.proxy.done) {
          liveVideos.delete(iid)
          continue
        }
        const cue = showStore.cueById(v.cueId)
        if (!cue || cue.type !== 'video') continue
        const route = videoRoute(cue, showStore.listOfCue(cue.id), settings.value)
        if (route.key === v.key) continue
        v.key = route.key
        const make = route.separate
          ? (offset: number, playCount: number) => videoSound(route.bus, cue, { ...voiceOpts(cue, v.o, route.bus), offset, playCount, fadeIn: 0 }, `${iid}:sound`)

          : null
        v.proxy.reroute(route.target, route.audio, make)
      }
    },
  )

  // ---------------------------------------------------------------- standby preload
  /**
   * audio cues that GO will start next: the standby cue (every audio cue of a group)
   * and the cues chained to it by auto-continue / auto-follow
   */
  function standbyAudio(max = 4): MediaCue[] {
    const list = showStore.activeList
    let cur = showStore.playheadCue
    const out: MediaCue[] = []
    for (let guard = 0; cur && out.length < max && guard < 50; guard++) {
      walk([cur], (c) => {
        if (c.type === 'audio' && c.file && out.length < max) out.push(c)
      })
      if (cur.continueMode === 'none') break
      const loc = locate(list.cues, cur.id)
      cur = (loc && loc.siblings[loc.index + 1]) || null
    }
    return out
  }

  /** cart buttons start instantly in the native engine: their files are kept prepared */
  const CART_PREPARE_MAX = 48
  function cartAudio(): MediaCue[] {
    const out: MediaCue[] = []
    for (const l of showStore.lists) {
      if (l.kind !== 'cart') continue
      walk(l.cues, (c) => {
        if (c.type === 'audio' && c.file && out.length < CART_PREPARE_MAX) out.push(c)
      })
    }
    return out
  }

  /** Mic cues in standby or on carts whose chain has plugins (their input's or their own) */
  function plugMics(): MicCue[] {
    const has = (c: MicCue) => [...(c.effects ?? []), ...(settings.value.inputs.find((i) => i.id === c.input)?.effects ?? [])].some((s) => s.kind === 'clap')
    const out: MicCue[] = []
    const list = showStore.activeList
    let cur = showStore.playheadCue
    for (let guard = 0; cur && guard < 50 && out.length < 4; guard++) {
      walk([cur], (c) => {
        if (c.type === 'mic' && c.input && has(c)) out.push(c)
      })
      if (cur.continueMode === 'none') break
      const loc = locate(list.cues, cur.id)
      cur = (loc && loc.siblings[loc.index + 1]) || null
    }
    for (const l of showStore.lists) if (l.kind === 'cart') walk(l.cues, (c) => {
      if (c.type === 'mic' && c.input && has(c) && out.length < 16) out.push(c)
    })
    return out
  }

  function prepareItem(cue: MediaCue): PrepareItem {
    return { bus: audioBusFor(cue, false), path: cue.file, plan: planOf(cue), channels: cue.fileChannels, effects: cue.effects ?? [], fxOwner: `cue:${cue.id}` }
  }

  let preloadTimer: ReturnType<typeof setTimeout> | null = null
  function preloadStandby() {
    if (preloadTimer) clearTimeout(preloadTimer)
    preloadTimer = setTimeout(() => {
      const keep = new Set<string>()
      const native: PrepareItem[] = []
      for (const cue of [...standbyAudio(), ...cartAudio()]) {
        if (wantsNative(cue)) {
          native.push(prepareItem(cue))
          continue
        }
        const url = mediaUrl(cue.file)
        if (wantsBuffer(cue)) preloadBuffer(audioEngine().bus(busOf(cue, showStore.listOfCue(cue.id), settings.value)).ctx, url)
        else {
          preloadAudio(url, cue.startAt)
          keep.add(url)
        }
      }
      keepPreloaded(keep)
      if (nativeAudio().available) {
        nativeAudio().prepare(native)
        const mics = plugMics().map((c) => ({ bus: micBus(c, false), input: c.input, fxOwner: `cue:${c.id}`, effects: c.effects ?? [] }))
        void tauriInvoke('audio_prepare_inputs', { items: mics }).catch(() => {})
      }
    }, 150)
  }
  watch(
    () =>
      [...standbyAudio(), ...cartAudio()]
        .map((c) => `${c.file}|${JSON.stringify(planOf(c))}|${wantsBuffer(c)}|${wantsNative(c)}|${audioBusFor(c, false)}|${JSON.stringify(c.effects ?? [])}`)
        .join('|') +
      // Mic cues whose plugins start ahead
      plugMics()
        .map((c) => `${c.id}|${c.input}|${JSON.stringify(c.effects ?? [])}`)
        .join('|'),
    preloadStandby,
    { immediate: true },
  )

  // ---------------------------------------------------------------- tick loop
  setInterval(() => runtime.tick(), 33)

  // ---------------------------------------------------------------- bus routing
  /** the show's buses plus the preview output */
  const engineBusIds = computed<EngineBusId[]>(() => [...busIds(settings.value), 'audition'])
  /** where a bus plays: the device and crosspoints of its patch, and its own volume */
  type BusRouting = Pick<AudioPatch, 'nativeDevice' | 'deviceId' | 'outputs' | 'routes'> & { volume: number }
  function routingOf(id: EngineBusId): BusRouting | undefined {
    const s = settings.value
    const b = id === 'audition' ? s.audition : s.buses[id]
    const p = patchOf(s, id)
    return b && p ? { nativeDevice: p.nativeDevice, deviceId: p.deviceId, outputs: p.outputs, routes: p.routes, volume: b.volume } : undefined
  }
  /** id → value of every bus, to see which ones changed */
  function perBus<T>(pick: (r: BusRouting) => T): Record<string, T> {
    const out: Record<string, T> = {}
    for (const id of engineBusIds.value) {
      const r = routingOf(id)
      if (r) out[id] = pick(r)
    }
    return out
  }

  // Web Audio buses are created on first use (see audioEngine): apply settings then, and on change
  async function applyDevice(id: EngineBusId, bus: AudioBus, dev: string) {
    dev = await webSinkFor(id, dev)
    if (!(await bus.setDevice(dev)) && dev) notify(t('err.device', { bus: id === 'audition' ? t('audition.name') : showStore.busName(id) }), 'info')
  }

  /**
   * With the native engine the bus device is picked among the native devices; the
   * Web Audio part of the bus (video sound, loops) follows it onto the browser output
   * with the same name, when there is one.
   */
  async function webSinkFor(id: EngineBusId, dev: string): Promise<string> {
    if (!nativeAudio().available) return dev
    const nd = routingOf(id)?.nativeDevice
    if (!nd) return ''
    const devices = nativeAudio().info.devices.length ? nativeAudio().info.devices : await nativeAudio().devices().catch(() => [])
    const name = devices.find((d) => d.id === nd)?.name
    if (!name) return ''
    const web = await listOutputDevices().catch(() => ({ devices: [] as { id: string; label: string }[] }))
    return web.devices.find((d) => d.label === name)?.id ?? ''
  }

  // native engine: buses, devices, channels and block sizes follow the settings
  function nativeConfig(): NativeConfig {
    return {
      enabled: true,
      buffers: { ...settings.value.audioBuffers },
      rates: { ...settings.value.audioRates },
      // a bus that is off opens no device
      buses: engineBusIds.value.flatMap((id) => {
        const r = routingOf(id)
        return r && (id === 'audition' || busEnabled(settings.value, id)) ? [{ bus: id, device: r.nativeDevice, outputs: r.outputs, routes: r.routes, volumeDb: r.volume }] : []
      }),
      // inputs that are off are not opened
      inputs: settings.value.inputs.filter((i) => i.enabled !== false).map((i) => ({ id: i.id, device: i.device, channels: [...i.channels] })),
      alignBuses: settings.value.alignBuses !== false,
    }
  }
  if (nativeAudio().available) {
    let configTimer: ReturnType<typeof setTimeout> | null = null
    let reported = ''
    watch(
      // volumes are left out: a fader goes straight to the engine (below), not through a reconfigure
      () => JSON.stringify({ ...nativeConfig(), buses: nativeConfig().buses.map(({ volumeDb: _v, ...b }) => b) }),
      () => {
        if (configTimer) clearTimeout(configTimer)
        configTimer = setTimeout(async () => {
          try {
            const status = await nativeAudio().configure(nativeConfig())
            const failed = status.filter((d) => !d.ok)
            const key = failed.map((d) => d.device + d.error).join('|')
            if (failed.length && key !== reported) notify(t('native.deviceFailed', { error: failed.map((d) => d.error).join(', ') }), 'info')
            reported = key
            preloadStandby()
            void nativeAudio().refreshInputs()
            // the buses' and inputs' effects (again: a bus may be new, the app restarted)
            fxResend()
            syncFx()
          } catch (e) {
            notify(String((e as Error)?.message ?? e))
          }
        }, 60)
      },
      { immediate: true },
    )
    // the Web Audio side of the buses follows a change of native device or engine
    watch(
      () => JSON.stringify(perBus((r) => r.nativeDevice)),
      () => {
        for (const id of engineBusIds.value) {
          const bus = audioEngine().existing(id)
          const r = routingOf(id)
          if (bus && r) void applyDevice(id, bus, r.deviceId)
        }
      },
    )
  }

  // ---------------------------------------------------------------- effects
  /** the buses' and inputs' chains to the engine (sent only when changed) */
  function syncFx() {
    for (const id of busIds(settings.value)) fxSet(`bus:${id}`, settings.value.buses[id]?.effects)
    for (const i of settings.value.inputs) fxSet(`input:${i.id}`, i.effects)
  }
  /** a cue's chain changed (the inspector): the voices it has playing follow */
  function cueFxChanged(cue: Cue) {
    if (!(isMediaCue(cue) || cue.type === 'mic')) return
    fxSet(`cue:${cue.id}`, cue.effects)
    // its voices on the Web Audio engine
    for (const i of runtime.running(cue.id)) runtime.handleOf(i.iid)?.setEffects?.(cue.effects)
  }
  /** a video's / text's geometry was edited: what it has on air follows at once */
  function cueGeometryChanged(cue: Cue) {
    if (cue.type !== 'video' && cue.type !== 'text') return
    for (const i of runtime.running(cue.id)) {
      const h = runtime.handleOf(i.iid)
      if (h instanceof VideoProxy || h instanceof TextProxy) h.setGeometry(cue.geometry)
    }
  }

  // ---------------------------------------------------------------- live levels
  // a playing cue's level, pan or matrix edited (inspector, undo, paste, OSC): what it has on
  // air follows at once, with a very short fade (as QLab). Cues that just started are left out
  /** cueId → its levels as last seen while on air */
  const onAirLevels = new Map<string, { level: number; pan: number; matrix: string }>()
  watch(
    () => {
      const out: Record<string, { level: number; pan: number; matrix: string }> = {}
      for (const i of running.value) {
        if (i.state === 'stopping' || out[i.cueId]) continue
        const c = showStore.cueById(i.cueId)
        if (c && (isMediaCue(c) || c.type === 'mic')) out[c.id] = { level: c.volume, pan: c.pan, matrix: JSON.stringify([c.matrix, c.outLevels]) }
      }
      return out
    },
    (now) => {
      for (const [id, v] of Object.entries(now)) {
        const was = onAirLevels.get(id)
        onAirLevels.set(id, v)
        if (!was) continue
        const c = showStore.cueById(id)
        if (!c || !(isMediaCue(c) || c.type === 'mic')) continue
        const spec: FadeSpec = { duration: 0.05, curve: 'linear', intensity: 0.5, relative: false, stopWhenDone: false, ride: true }
        if (was.level !== v.level) spec.level = v.level
        if (was.pan !== v.pan) spec.pan = v.pan
        if (was.matrix !== v.matrix) spec.matrix = { matrix: c.matrix.map((r) => [...r]), outLevels: [...c.outLevels] }
        if (spec.level !== undefined || spec.pan !== undefined || spec.matrix) runtime.fadeCue(id, spec)
      }
      for (const id of [...onAirLevels.keys()]) if (!(id in now)) onAirLevels.delete(id)
    },
    // no deep watch: the getter makes a new object each time, so it runs on every level change
  )

  // ---------------------------------------------------------------- live range and loops
  // an Audio or Video cue's start, end, slices or play count edited while it plays: what it has
  // on air carries on under the new plan (a loop shortened past where it is starts over). A
  // video's sound and picture both follow (VideoProxy.replan). A burst of edits (a marker
  // dragged on the waveform) is sent once it settles: a replan that moves the position re-opens
  // the source (a short gap in the sound); in the native engine one that keeps it is taken
  // without a gap. The picture is always sought again
  const REPLAN_SETTLE_MS = 150
  /** the plan each cue on air plays now (as sent to its voices) */
  const onAirPlans = new Map<string, string>()
  /** edits waiting to settle: the latest plan of the cue, and its timer */
  const pendingPlans = new Map<string, { plan: string; timer: ReturnType<typeof setTimeout> }>()
  function sendPlan(id: string) {
    const p = pendingPlans.get(id)
    pendingPlans.delete(id)
    // stopped meanwhile, or edited back to what it plays: nothing to do
    if (!p || !onAirPlans.has(id) || onAirPlans.get(id) === p.plan) return
    onAirPlans.set(id, p.plan)
    const spec = JSON.parse(p.plan)
    for (const i of runtime.running(id)) runtime.handleOf(i.iid)?.replan?.(i.heldLoop ? { ...spec, playCount: 0 } : spec)
  }
  watch(
    () => {
      const out: Record<string, string> = {}
      for (const i of running.value) {
        if (i.state === 'stopping' || out[i.cueId]) continue
        const c = showStore.cueById(i.cueId)
        if (c?.type === 'audio' || c?.type === 'video') out[c.id] = JSON.stringify(planOf({ startAt: c.startAt, endAt: c.endAt, slices: c.slices, firstSlicePlayCount: c.firstSlicePlayCount, playCount: c.playCount }))
      }
      return out
    },
    (now) => {
      for (const [id, plan] of Object.entries(now)) {
        const was = onAirPlans.get(id)
        if (was === undefined) {
          // just started: it plays this plan already
          onAirPlans.set(id, plan)
          continue
        }
        const pending = pendingPlans.get(id)
        if (pending?.plan === plan || (!pending && was === plan)) continue
        if (pending) clearTimeout(pending.timer)
        pendingPlans.set(id, { plan, timer: setTimeout(() => sendPlan(id), REPLAN_SETTLE_MS) })
      }
      for (const id of [...onAirPlans.keys()]) {
        if (id in now) continue
        onAirPlans.delete(id)
        const pending = pendingPlans.get(id)
        if (pending) clearTimeout(pending.timer)
        pendingPlans.delete(id)
      }
    },
  )

  /** gain reduction of an owner's chain in the Web Audio engine (meters; slots in the
   * Web list, CLAP ones left out) */
  function webFxGr(owner: string): number[] {
    if (owner.startsWith('bus:')) return audioEngine().existing(owner.slice(4))?.fxGr() ?? []
    if (owner.startsWith('cue:')) {
      let out: number[] = []
      for (const i of runtime.running(owner.slice(4))) {
        const g = runtime.handleOf(i.iid)?.fxGr?.() ?? []
        out = g.map((v, k) => Math.max(v, out[k] ?? 0))
      }
      return out
    }
    return []
  }

  /** a Fade cue on a bus's or an input's effects (the engines move them) */
  function fadeChainFx(owner: string, list: { slot: string; param: string; value: number }[], spec: FadeSpec) {
    if (nativeAudio().available) {
      const fx = list.map((f) => {
        const s = fxSlotOf(owner, f.slot)
        // a plugin's value is not known in the engine: where it is now
        let from: number | null = null
        if (s?.kind === 'clap') from = typeof s.params[f.param] === 'number' ? s.params[f.param] : (fxStore.info[owner]?.[f.slot]?.params.find((p) => String(p.id) === f.param)?.value ?? null)
        return { slot: f.slot, key: f.param, to: f.value, from }
      })
      void tauriInvoke('audio_fx_fade', { owner, fx, duration: spec.duration, curve: spec.curve, intensity: spec.intensity }).catch((e) => console.warn('audio_fx_fade', e))
    }
    // the Web Audio side of a bus
    if (owner.startsWith('bus:')) audioEngine().existing(owner.slice(4))?.fadeFx(list, spec.duration, spec.curve, spec.intensity)
  }

  /** the effect slot `slot` of `owner` in the show */
  function fxSlotOf(owner: string, slot: string): FxSlot | undefined {
    const [kind, id] = [owner.slice(0, owner.indexOf(':')), owner.slice(owner.indexOf(':') + 1)]
    let list: FxSlot[] | undefined
    if (kind === 'bus') list = settings.value.buses[id]?.effects
    else if (kind === 'input') list = settings.value.inputs.find((i) => i.id === id)?.effects
    else if (kind === 'cue') {
      const c = showStore.cueById(id)
      if (c && (isMediaCue(c) || c.type === 'mic')) list = c.effects
    }
    return list?.find((s) => s.id === slot)
  }
  if (nativeAudio().available) {
    watch(
      () => JSON.stringify([busIds(settings.value).map((id) => settings.value.buses[id]?.effects ?? []), settings.value.inputs.map((i) => i.effects ?? [])]),
      () => syncFx(),
    )
    let crashNoted = 0
    onFxEvent((e) => {
      const d = (e.data ?? {}) as Record<string, unknown>
      const slot = fxSlotOf(e.owner, e.slot)
      if (e.kind === 'param' && slot) {
        const k = String(d.id)
        if (slot.params[k] !== Number(d.value)) slot.params[k] = Number(d.value)
      } else if (e.kind === 'state' && slot?.clap && typeof d.data === 'string') {
        if (slot.clap.state !== d.data) slot.clap.state = d.data
      } else if (e.kind === 'error') {
        notify(t('fx.pluginError', { name: slot?.clap?.name ?? '?', error: String(d.msg ?? '') }))
      } else if (e.kind === 'crashed' && Date.now() - crashNoted > 5000) {
        crashNoted = Date.now()
        notify(t('fx.hostCrashed'))
      }
    })
  }

  // the Web Audio buses' effects (built-in ones)
  watch(
    () => JSON.stringify(busIds(settings.value).map((id) => settings.value.buses[id]?.effects ?? [])),
    () => {
      for (const id of busIds(settings.value)) audioEngine().existing(id)?.setEffects(settings.value.buses[id]?.effects)
    },
  )
  audioEngine().onCreate = (id, bus) => {
    const r = routingOf(id)
    if (!r) return
    bus.setVolume(r.volume)
    if (id !== 'audition') bus.setEffects(settings.value.buses[id]?.effects)
    void applyDevice(id, bus, r.deviceId)
  }
  // volumes follow the fader as it moves, on both engines
  watch(
    () => perBus((r) => r.volume),
    (now, before) => {
      for (const [id, v] of Object.entries(now)) {
        if (before?.[id] === v) continue
        audioEngine().existing(id)?.setVolume(v)
        if (nativeAudio().available) nativeAudio().volume(id, v)
      }
    },
  )
  watch(
    () => perBus((r) => r.deviceId),
    (now, before) => {
      for (const [id, dev] of Object.entries(now)) {
        if (before?.[id] === dev) continue
        const bus = audioEngine().existing(id)
        if (bus) void applyDevice(id, bus, dev)
      }
    },
  )
  // output names in notices ("Ledwall not connected…")
  videoBridge().outputName = (target) => showStore.targetName(target)
  // the video buses the app draws: output windows and NDI sources (one thread each)
  watch(
    () =>
      JSON.stringify([
        ...settings.value.windowOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: showStore.targetName(o.id), kind: 'window' })),
        ...settings.value.ndiOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: showStore.targetName(o.id), kind: 'ndi', width: o.width, height: o.height, fps: o.fps })),
        ...settings.value.obsOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: showStore.targetName(o.id), kind: 'obs', width: o.width, height: o.height, fps: o.fps })),
      ]),
    (json) => {
      const buses = JSON.parse(json) as { id: string }[]
      videoBridge().setNative(buses.map((b) => b.id))
      if (isTauri) tauriInvoke('video_configure', { buses }).catch((e) => console.warn('video_configure', e))
    },
    { immediate: true },
  )
  // the audio patches playing into the DAW plugin (used by a bus that is on): its "Bus" list
  watch(
    () =>
      JSON.stringify(
        settings.value.patches
          .filter((p) => p.nativeDevice.startsWith(`${VIRTUAL_DEVICE}daw:`) && busIds(settings.value).some((id) => busEnabled(settings.value, id) && patchOf(settings.value, id)?.id === p.id))
          .map((p) => [p.nativeDevice.slice(`${VIRTUAL_DEVICE}daw:`.length), showStore.patchName(p.id)]),
      ),
    (json) => {
      if (isTauri) tauriInvoke('daw_index', { buses: JSON.parse(json) }).catch(() => {})
    },
    { immediate: true },
  )
  // GPU video decoding, for the videos started from then on
  watch(
    () => settings.value.videoHardwareDecode !== false,
    (hardware) => {
      if (isTauri) tauriInvoke('video_options', { hardware }).catch(() => {})
    },
    { immediate: true },
  )

  // the output window plays video sound on the bus devices: keep it informed
  watch(
    () => Object.fromEntries(busIds(settings.value).map((id) => [id, { sinkId: routingOf(id)?.deviceId ?? '', volumeDb: settings.value.buses[id].volume }])),
    (buses) => videoBridge().post({ t: 'buses', buses }),
    { immediate: true },
  )

  return {
    resume,
    runtime,

    running,
    runningByRef,
    toasts,
    allPaused,
    notify,
    isLoaded,
    asrunVersion,
    goCount,
    go,
    goFrom,
    triggerCue,
    pressCue,
    tapCue,
    loopCue,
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
    cueFxChanged,
    webFxGr,
    cueGeometryChanged,
  }
})
