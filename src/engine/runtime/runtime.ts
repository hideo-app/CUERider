/**
 * Playback runtime, modelled on QLab 5 (pure TypeScript, dependencies injected so it
 * can be unit-tested with fake handles and fake timers).
 *
 * Timing: pre-wait → action. The post-wait starts with the action; auto-continue fires
 * the next cue after the post-wait, auto-follow when the action ends.
 */
import type { Cue, CueList, GroupCue, ShowSettings, TimecodeCue, TransitionMode, VideoTarget } from '../../types'
import { defaultTransition, isGroupCue, isMediaCue, isVisualCue, mediaEnd } from '../../types'
import { Timer, TimerHandle, type FadeSpec, type Handle } from '../handle'
import type { GeoFade } from '../../model/geometry'
import type { FadeCue } from '../../types'

/** the geometry parts a Fade cue moves (none: undefined) */
function geoFadeOf(cue: FadeCue): GeoFade | undefined {
  const g = cue.geometry
  if (!g) return undefined
  const out: GeoFade = {}
  if (g.x.enabled) out.x = g.x.value
  if (g.y.enabled) out.y = g.y.value
  if (g.scale.enabled) out.scale = g.scale.value
  if (g.rotation.enabled) out.rotation = g.rotation.value
  if (g.crop.enabled) out.crop = { ...g.crop.value }
  return Object.keys(out).length ? out : undefined
}
import { isSkipped, locate } from '../../model/tree'
import { dbToGain, isImageFile } from '../../utils/format'
import { planOf } from '../segments'

/** a cart pad held down longer than this loops what it plays */
export const HOLD_LOOP_MS = 3000
/** a cue that can be put in loop while it plays (a still picture has no loop) */
const canLoop = (cue: Cue) => isMediaCue(cue) && !isImageFile(cue.file)

export type RunState = 'prewait' | 'running' | 'paused' | 'stopping'

/** how a cue was started */
export type FireVia = 'go' | 'trigger' | 'chain' | 'child' | 'preview' | 'transport'

export interface Instance {
  iid: string
  cueId: string
  listId: string
  /** group instance this one belongs to */
  parentIid: string | null
  type: Cue['type']
  number: string
  name: string
  color: string
  state: RunState
  elapsed: number
  duration: number
  prewaitElapsed: number
  prewaitDuration: number
  loop: boolean
  /** put in loop while on air (its pad held down): the cue itself is not changed */
  heldLoop?: boolean
  seekable: boolean
  fromCart: boolean
  preview: boolean
  videoTarget?: VideoTarget
}

export interface MediaStartOptions {
  fadeIn: number
  /** seconds from the trimmed start (Load to time) */
  offset: number
  /** started as a preview (audition), directly or inside a previewed group */
  preview: boolean
}

export interface RuntimeDeps {
  findCue(id: string): Cue | null
  listOf(id: string): CueList | null
  isArmed(c: Cue): boolean
  targetOf(c: Cue): string
  /** the video output a Video / Text cue plays on ("Automatic" resolved) */
  videoTargetOf(c: Cue): string
  settings(): ShowSettings
  /** media / text cues; throws if the cue cannot play */
  createHandle(cue: Cue, iid: string, opts: MediaStartOptions): Handle
  setArm(id: string, armed: boolean): void
  setTarget(id: string, target: string): void
  setPlayhead(list: CueList, id: string): void
  sendNetwork(cue: Cue): void
  /** MIDI cue: its message ('on') or the matching release of a held Note On / CC ('off') */
  sendMidi?(cue: Cue, phase: 'on' | 'off'): void
  /** Timecode cue: the generator (MTC / LTC), running until stopped or its duration */
  timecode?(cue: TimecodeCue, iid: string): Handle
  /** a MIDI cue on a MIDI file: its player */
  midiFile?(cue: Extract<Cue, { type: 'midi' }>, iid: string): Handle
  /** a top-level list cue finished playing (auto-remove) */
  played(cue: Cue): void
  notify(msg: string, cue?: Cue): void
  /** a media / text cue started playing on air (not previews): as-run log */
  onAir?(inst: Instance, cue: Cue): void
  /** an instance reported by onAir is gone; `stopped` = by a stop / panic, not by its end */
  offAir?(inst: Instance, stopped: boolean): void
  /** a Fade cue on the effects of a bus or an input ("bus:<id>", "input:<id>") */
  fadeChainFx?(owner: string, fx: { slot: string; param: string; value: number }[], spec: FadeSpec): void
  /** reactive wrapper for new instances (Vue `reactive`), identity in tests */
  track<T extends object>(o: T): T
  random?(): number
}

interface Control {
  inst: Instance
  handle: Handle | null
  prewait: Timer | null
  /** pending post-wait timers started by this instance (they outlive the instance) */
  timers: Set<Timer>
  /** stopped by the operator: no auto-follow */
  stopped: boolean
  /** group started with GO/trigger: its first media child applies the transition */
  transitionArmed?: boolean
  /** live children (group instances) */
  children: Set<string>
  /** group: called when a child ends */
  onChildEnd?: (child: Instance) => void
  ended: boolean
  /** its loops were left by a devamp */
  devamped?: boolean
}

let seq = 0
const newIid = () => `i${Date.now().toString(36)}${(seq++).toString(36)}`

/** a playlist group's place: its order (cue ids) and the item playing */
export interface PlaylistState {
  order: string[]
  index: number
}

/** an instance a reloaded page takes over (see Runtime.adopt) */
export interface AdoptSpec {
  cue: Cue
  iid: string
  parentIid: string | null
  /** seconds into its action (into its pre-wait, with `prewait`) */
  elapsed: number
  paused: boolean
  preview: boolean
  /** its handle, already running (media, text, timecode, timers); none for groups */
  handle: Handle | null
  /** still in its pre-wait: seconds of it gone by */
  prewait?: number
  /** was on the as-run log (its end gets written when it ends) */
  onAir: boolean
  /** auto-continue post-wait still to come, in seconds (null = none) */
  postWaitLeft: number | null
  playlist?: PlaylistState
  /** was put in loop by its pad; `cue` already has the loop */
  heldLoop?: boolean
}

export class Runtime {
  readonly instances: Instance[] = []
  private controls = new Map<string, Control>()
  /** Load cues: cueId → load time */
  readonly loaded = new Map<string, number>()
  /** random groups: ids already played in the current round */
  private randomPlayed = new Map<string, Set<string>>()
  paused = false
  onChange?: () => void
  private readonly d: RuntimeDeps

  constructor(deps: RuntimeDeps) {
    this.d = deps
  }

  // ---------------------------------------------------------------- queries
  running(cueId: string): Instance[] {
    return this.instances.filter((i) => i.cueId === cueId)
  }

  isRunning(cueId: string): boolean {
    return this.instances.some((i) => i.cueId === cueId && i.state !== 'stopping')
  }

  handleOf(iid: string): Handle | null {
    return this.controls.get(iid)?.handle ?? null
  }

  /** a media / text cue's handle, as the runtime would make it (a reloaded page restarts Web Audio cues with it) */
  handleFor(cue: Cue, iid: string, opts: MediaStartOptions): Handle {
    return this.d.createHandle(cue, iid, opts)
  }

  /** where a playlist group is (to be taken over after a page reload) */
  playlistState(iid: string): PlaylistState | undefined {
    return this.playlists.get(iid)?.()
  }

  /** post-wait still to come for an instance, seconds (null = none pending) */
  postWaitLeft(iid: string): number | null {
    const t = [...(this.controls.get(iid)?.timers ?? [])][0]
    return t ? Math.max(0, t.duration - t.elapsed) : null
  }

  // ---------------------------------------------------------------- taking over
  /**
   * An instance that kept running while the page reloaded (its sound in the native
   * engine, its picture in an output): it joins the runtime as if it had been started
   * here, without starting its action again. Parents must be adopted before children.
   */
  adopt(a: AdoptSpec): Instance | null {
    const { cue } = a
    const list = this.d.listOf(cue.id)
    if (!list || this.controls.has(a.iid)) return null
    const parent = a.parentIid ? this.controls.get(a.parentIid) : undefined
    const parentIid = parent ? a.parentIid : null
    const via: FireVia = a.preview ? 'preview' : parentIid ? 'child' : 'trigger'
    const inst: Instance = this.d.track({
      iid: a.iid,
      cueId: cue.id,
      listId: list.id,
      parentIid,
      type: cue.type,
      number: cue.number,
      name: cue.name,
      color: cue.color,
      state: a.prewait !== undefined ? 'prewait' : 'running',
      elapsed: a.prewait !== undefined ? 0 : a.elapsed,
      duration: 0,
      prewaitElapsed: a.prewait ?? 0,
      prewaitDuration: cue.preWait,
      loop: isMediaCue(cue) ? cue.playCount === 0 : false,
      heldLoop: a.heldLoop,
      seekable: isMediaCue(cue) || cue.type === 'timecode',
      fromCart: list.kind === 'cart',
      preview: a.preview,
      videoTarget: isVisualCue(cue) ? this.d.videoTargetOf(cue) : undefined,
    } satisfies Instance)
    const ctl: Control = { inst, handle: null, prewait: null, timers: new Set(), children: new Set(), ended: false, stopped: false }
    this.controls.set(inst.iid, ctl)
    this.instances.push(inst)
    parent?.children.add(inst.iid)

    if (a.prewait !== undefined) {
      ctl.prewait = new Timer(cue.preWait, () => this.startAction(cue, ctl, via, this.d.isArmed(cue)), a.prewait)
      ctl.prewait.start()
      if (a.paused) {
        ctl.prewait.pause()
        inst.state = 'paused'
      }
      this.onChange?.()
      return inst
    }
    if (a.postWaitLeft !== null && cue.continueMode === 'auto-continue' && !a.preview) this.schedulePostWait(ctl, cue, via, a.postWaitLeft)
    let handle = a.handle
    if (isGroupCue(cue)) {
      handle = this.groupHandle(cue, ctl, { elapsed: a.elapsed, playlist: a.playlist })
      void handle.start()
    }
    if (!handle) {
      this.remove(inst.iid)
      return null
    }
    ctl.handle = handle
    handle.onEnded = () => this.finish(ctl, cue, via)
    if (cue.triggers.duck.enabled && !a.preview) {
      this.duckers.set(inst.iid, { listId: inst.listId, gain: dbToGain(-Math.abs(cue.triggers.duck.amount)), fade: cue.triggers.duck.fadeTime })
      this.applyDucking(inst.listId)
    } else if (handle.duck) this.applyDuckTo(inst, handle, 0)
    if (a.onAir && !a.preview) this.onAirIds.add(inst.iid)
    if (a.paused) {
      handle.pause()
      inst.state = 'paused'
    }
    this.onChange?.()
    return inst
  }

  // ---------------------------------------------------------------- firing
  /**
   * Start a cue. Applies the QLab second-trigger rules when the cue is already running.
   * Returns the new instance, or null if nothing started.
   */
  trigger(cue: Cue, via: FireVia = 'trigger', parentIid: string | null = null): Instance | null {
    const live = this.instances.filter((i) => i.cueId === cue.id && i.state !== 'stopping' && !i.preview)
    if (live.length && via !== 'preview') {
      const st = cue.triggers.secondTrigger
      switch (st) {
        case 'nothing':
          // a paused cue is resumed by a new start (QLab Start cue semantics)
          if (live.some((i) => i.state === 'paused')) live.forEach((i) => this.resume(i.iid))
          return null
        case 'panic':
          live.forEach((i) => this.stop(i.iid, this.d.settings().panicFade))
          return null
        case 'stop':
        case 'hardStop':
          live.forEach((i) => this.stop(i.iid, 0))
          return null
        case 'hardStopRestart':
          live.forEach((i) => this.stop(i.iid, 0))
          break
        case 'devamp':
          live.forEach((i) => this.devamp(i.iid, 'cue'))
          return null
        case 'newInstance':
          break
      }
    }
    return this.fire(cue, via, parentIid)
  }

  // ---------------------------------------------------------------- pads held down
  /** pads down now: cue id → its timer, and whether what it played has ended by itself meanwhile */
  private holds = new Map<string, { timer: ReturnType<typeof setTimeout>; ended: boolean }>()

  /**
   * A key, pad or button that will also be released (`release`) starts the cue. On a cart,
   * held for HOLD_LOOP_MS it puts what plays in loop; a sound that ended before starts again,
   * looped. Not with hold-to-play, where holding already means something else.
   */
  press(cue: Cue) {
    this.cancelHold(cue.id)
    if (this.stopHeldLoop(cue)) return
    const st = cue.triggers.secondTrigger
    const leavesLoop = st === 'devamp' && this.instances.some((i) => i.cueId === cue.id && i.state !== 'stopping' && !i.preview)
    if (this.d.listOf(cue.id)?.kind === 'cart' && canLoop(cue) && !cue.triggers.onRelease && !leavesLoop && this.d.isArmed(cue)) {
      const hold = { ended: false, timer: setTimeout(() => this.holdElapsed(cue.id), HOLD_LOOP_MS) }
      this.holds.set(cue.id, hold)
    }
    this.trigger(cue)
  }

  /** an operator's start with no release to wait for (MIDI CC or program, a key on the output window) */
  tap(cue: Cue) {
    if (!this.stopHeldLoop(cue)) this.trigger(cue)
  }

  /**
   * A new tap on a pad put in loop by holding it fades it out. Only where the second trigger is
   * "nothing" (any other one says itself what happens) and not on a paused one, which resumes.
   * Starts nobody taps (clock, timecode, OSC, Start cues) go through `trigger`: they never stop it.
   */
  private stopHeldLoop(cue: Cue): boolean {
    if (cue.triggers.secondTrigger !== 'nothing') return false
    const loops = this.instances.filter((i) => i.cueId === cue.id && i.heldLoop && (i.state === 'running' || i.state === 'prewait'))
    for (const i of loops) this.stop(i.iid, this.d.settings().panicFade)
    return loops.length > 0
  }

  private holdElapsed(cueId: string) {
    const ended = this.holds.get(cueId)?.ended ?? false
    this.holds.delete(cueId)
    // as it is now: it may have been edited, or removed, meanwhile
    const cue = this.d.findCue(cueId)
    if (cue) this.loopCue(cue, ended)
  }

  /** the pad is no longer down (or nobody can tell any more) */
  cancelHold(cueId: string) {
    clearTimeout(this.holds.get(cueId)?.timer)
    this.holds.delete(cueId)
  }

  /** put what a cue has on air in loop; with `start`, if nothing plays it starts looped */
  loopCue(cue: Cue, start: boolean) {
    const live = this.instances.filter((i) => i.cueId === cue.id && i.state !== 'stopping' && !i.preview)
    if (!live.length) {
      if (start) this.fire(cue, 'trigger', null, canLoop(cue))
      return
    }
    if (!isMediaCue(cue) || !canLoop(cue)) return
    for (const i of live) {
      const ctl = this.controls.get(i.iid)
      if (!ctl || i.loop || ctl.devamped) continue
      // in its pre-wait it will start looped (startAction)
      if (ctl.handle) {
        if (!ctl.handle.replan) continue
        ctl.handle.replan(planOf({ ...cue, playCount: 0 }))
      }
      i.loop = i.heldLoop = true
    }
    this.onChange?.()
  }

  private devamp(iid: string, mode: 'slice' | 'cue', onSliceEnd?: () => void) {
    const ctl = this.controls.get(iid)
    if (!ctl?.handle?.devamp) return
    ctl.devamped = true
    ctl.handle.devamp(mode, onSliceEnd)
  }

  /** the key or pad is up: ends a hold; second trigger on release (hold-to-play) */
  release(cue: Cue) {
    this.cancelHold(cue.id)
    if (!cue.triggers.onRelease) return
    const live = this.instances.filter((i) => i.cueId === cue.id && i.state !== 'stopping')
    const st = cue.triggers.secondTrigger === 'nothing' ? 'stop' : cue.triggers.secondTrigger
    for (const i of live) this.stop(i.iid, st === 'panic' ? this.d.settings().panicFade : 0)
  }

  private fire(cue: Cue, via: FireVia, parentIid: string | null, heldLoop = false): Instance | null {
    const list = this.d.listOf(cue.id)
    if (!list) return null
    const armed = this.d.isArmed(cue)
    if (!armed && cue.skipIfDisarmed) {
      // removed from sequences entirely: pass the chain on
      if (via === 'chain' || via === 'child') this.chainNext(cue, parentIid, via)
      return null
    }
    const inst: Instance = this.d.track({
      iid: newIid(),
      cueId: cue.id,
      listId: list.id,
      parentIid,
      type: cue.type,
      number: cue.number,
      name: cue.name,
      color: cue.color,
      state: 'running',
      elapsed: 0,
      duration: 0,
      prewaitElapsed: 0,
      prewaitDuration: cue.preWait,
      loop: heldLoop || (isMediaCue(cue) ? cue.playCount === 0 : false),
      heldLoop,
      seekable: isMediaCue(cue) || cue.type === 'timecode',
      fromCart: list.kind === 'cart',
      // the children of a previewed group are previews too
      preview: via === 'preview' || !!(parentIid && this.controls.get(parentIid)?.inst.preview),
      videoTarget: isVisualCue(cue) ? this.d.videoTargetOf(cue) : undefined,
    } satisfies Instance)
    const ctl: Control = { inst, handle: null, prewait: null, timers: new Set(), children: new Set(), ended: false, stopped: false }
    this.controls.set(inst.iid, ctl)
    this.instances.push(inst)
    if (parentIid) this.controls.get(parentIid)?.children.add(inst.iid)

    const begin = () => this.startAction(cue, ctl, via, armed)
    if (cue.preWait > 0) {
      inst.state = 'prewait'
      ctl.prewait = new Timer(cue.preWait, begin)
      ctl.prewait.start()
      if (this.paused) {
        ctl.prewait.pause()
        inst.state = 'paused'
      }
    } else begin()
    this.onChange?.()
    return inst
  }

  private startAction(cue: Cue, ctl: Control, via: FireVia, armed: boolean) {
    const inst = ctl.inst
    ctl.prewait = null
    if (ctl.ended) return
    inst.state = 'running'

    // post-wait / auto-continue: counted from the start of the action
    if (cue.continueMode === 'auto-continue' && via !== 'preview') this.schedulePostWait(ctl, cue, via)

    if (!armed) {
      // disarmed: no action, but sequences go on
      this.finish(ctl, cue, via)
      return
    }

    let handle: Handle | null = null
    try {
      handle = this.action(inst.heldLoop && isMediaCue(cue) ? { ...cue, playCount: 0 } : cue, ctl, via)
    } catch (e) {
      this.d.notify(String((e as Error).message ?? e), cue)
      this.finish(ctl, cue, via)
      return
    }
    if (!handle) {
      this.finish(ctl, cue, via)
      return
    }
    ctl.handle = handle
    handle.onEnded = () => {
      const hold = this.holds.get(cue.id)
      if (hold && !inst.preview) hold.ended = !ctl.stopped
      this.finish(ctl, cue, via)
    }
    if (cue.triggers.duck.enabled && via !== 'preview') {
      this.duckers.set(inst.iid, { listId: inst.listId, gain: dbToGain(-Math.abs(cue.triggers.duck.amount)), fade: cue.triggers.duck.fadeTime })
      this.applyDucking(inst.listId)
    } else if (handle.duck) this.applyDuckTo(inst, handle, 0)
    handle
      .start()
      .then(() => {
        if (!ctl.ended && !inst.preview && (cue.type === 'audio' || cue.type === 'video' || cue.type === 'text' || cue.type === 'mic')) {
          this.onAirIds.add(inst.iid)
          this.d.onAir?.(inst, cue)
        }
        if (this.paused && !ctl.ended) {
          handle!.pause()
          inst.state = 'paused'
        }
      })
      .catch((e) => {
        this.d.notify(String((e as Error).message ?? e), cue)
        handle!.onEnded = undefined
        handle!.stop(0)
        this.finish(ctl, cue, via)
      })
  }

  /** what the cue does; returns a handle for cues with a duration */
  private action(cue: Cue, ctl: Control, via: FireVia): Handle | null {
    const iid = ctl.inst.iid
    switch (cue.type) {
      case 'audio':
      case 'video':
      case 'text': {
        let fadeIn = 'fadeIn' in cue ? cue.fadeIn : 0
        let transition = via === 'go' || via === 'trigger'
        const parent = ctl.inst.parentIid ? this.controls.get(ctl.inst.parentIid) : undefined
        if (!transition && parent?.transitionArmed) {
          transition = true
          if (parent.inst.type === 'group' && !this.isTimeline(parent)) parent.transitionArmed = false
        }
        if (transition) fadeIn = this.applyTransition(cue, iid, fadeIn)
        const offset = this.loaded.get(cue.id) ?? 0
        this.loaded.delete(cue.id)
        return this.d.createHandle(cue, iid, { fadeIn, offset, preview: ctl.inst.preview })
      }
      case 'group':
        if (via === 'go' || via === 'trigger') {
          ctl.transitionArmed = true
          // timeline: every child started at once may transition; then disarm
          setTimeout(() => (ctl.transitionArmed = false), 0)
        }
        return this.groupHandle(cue, ctl)
      case 'fade': {
        const spec: FadeSpec = {
          duration: cue.duration,
          curve: cue.curve,
          intensity: cue.intensity,
          relative: cue.relative,
          level: cue.level.enabled ? cue.level.value : undefined,
          pan: cue.pan.enabled ? cue.pan.value : undefined,
          rate: cue.rate.enabled ? cue.rate.value : undefined,
          opacity: cue.opacity.enabled ? cue.opacity.value : undefined,
          matrix: cue.matrix.enabled ? { matrix: cue.matrix.matrix, outLevels: cue.matrix.outLevels } : undefined,
          fx: cue.effects?.enabled ? cue.effects.targets.filter((x) => !x.owner).map((x) => ({ ...x })) : undefined,
          geometry: geoFadeOf(cue),
          stopWhenDone: cue.stopWhenDone,
        }
        if (!spec.fx?.length) delete spec.fx
        // a bus's / an input's effects: once, whatever plays
        const chains = new Map<string, { slot: string; param: string; value: number }[]>()
        for (const x of cue.effects?.enabled ? cue.effects.targets : []) if (x.owner) chains.set(x.owner, [...(chains.get(x.owner) ?? []), { slot: x.slot, param: x.param, value: x.value }])
        for (const [owner, fx] of chains) this.d.fadeChainFx?.(owner, fx, spec)
        const target = this.d.targetOf(cue)
        if (!target && !chains.size) this.d.notify('fade-no-target', cue)
        for (const t of target ? this.targetInstances(target, iid) : []) this.applyFade(t.iid, spec)
        return new TimerHandle(cue.duration)
      }
      case 'start': {
        const t = this.d.findCue(this.d.targetOf(cue))
        if (t) {
          const paused = this.running(t.id).filter((i) => i.state === 'paused')
          if (paused.length) paused.forEach((i) => this.resume(i.iid))
          else this.trigger(t, 'transport')
        }
        return null
      }
      case 'stop': {
        const target = this.d.targetOf(cue)
        for (const t of this.targetInstances(target, iid)) this.stop(t.iid, cue.fadeTime)
        return cue.fadeTime > 0 ? new TimerHandle(cue.fadeTime) : null
      }
      case 'pause':
        for (const t of this.targetInstances(this.d.targetOf(cue), iid)) this.pause(t.iid)
        return null
      case 'load': {
        const t = this.d.findCue(this.d.targetOf(cue))
        if (t) this.load(t, cue.loadTime)
        return null
      }
      case 'reset': {
        const t = this.d.findCue(this.d.targetOf(cue))
        if (t) this.resetCue(t)
        return null
      }
      case 'devamp': {
        const targets = this.targetInstances(this.d.targetOf(cue), iid)
        for (const t of targets) {
          this.devamp(t.iid, cue.devampMode, () => {
            if (cue.startNext) this.chainNext(cue, ctl.inst.parentIid, 'chain')
            if (cue.startNext && cue.stopTarget) this.stop(t.iid, 0)
          })
        }
        return null
      }
      case 'goto': {
        const target = this.d.targetOf(cue)
        const list = this.d.listOf(target)
        if (list) this.d.setPlayhead(list, target)
        return null
      }
      case 'target':
        if (cue.targetId) this.d.setTarget(cue.targetId, cue.newTargetId)
        return null
      case 'arm':
      case 'disarm':
        if (cue.targetId) this.d.setArm(this.d.targetOf(cue), cue.type === 'arm')
        return null
      case 'wait':
        return new TimerHandle(cue.duration)
      case 'network':
        this.d.sendNetwork(cue)
        return null
      case 'midi': {
        if (cue.kind === 'file') return this.d.midiFile?.(cue, iid) ?? new TimerHandle(cue.fileDuration)
        this.d.sendMidi?.(cue, 'on')
        if (!cue.hold || (cue.kind !== 'noteOn' && cue.kind !== 'cc')) return null
        // held: running until stopped / its duration, then the "off" goes out
        return new TimerHandle(cue.duration > 0 ? cue.duration : Infinity, () => this.d.sendMidi?.(cue, 'off'))
      }
      case 'mic':
        // a live input on a bus: the media handle maker knows the engine
        return this.d.createHandle(cue, iid, { fadeIn: cue.fadeIn, offset: 0, preview: ctl.inst.preview })
      case 'timecode':
        return this.d.timecode?.(cue, iid) ?? new TimerHandle(cue.duration > 0 ? cue.duration : Infinity)
      case 'memo':
        return null
    }
  }

  /**
   * QLab "fade & stop others" / CueRider transitions: a new audio/video/text started with
   * GO or a trigger fades out same-kind cues of the same list or cart (videos/text: same output).
   */
  private applyTransition(cue: Cue, iid: string, fadeIn: number): number {
    if (!isMediaCue(cue) && cue.type !== 'text') return fadeIn
    const s = this.d.settings()
    const list = this.d.listOf(cue.id)
    let mode: TransitionMode = defaultTransition(list, s)
    let time = s.transitionTime
    if (isMediaCue(cue)) {
      if (cue.transition !== 'default') mode = cue.transition
      if (cue.transitionTime > 0) time = cue.transitionTime
    }
    // a ducking cue plays over the others by definition
    if (mode === 'overlap' || cue.triggers.duck.enabled) return fadeIn
    const self = this.controls.get(iid)?.inst
    const target = isVisualCue(cue) ? this.d.videoTargetOf(cue) : undefined
    const others = this.instances.filter(
      (i) =>
        i.iid !== iid &&
        !i.preview &&
        i.type === cue.type &&
        i.listId === list?.id &&
        i.videoTarget === target &&
        // never fade siblings started by the same group
        !(self?.parentIid && i.parentIid === self.parentIid) &&
        (i.state === 'running' || i.state === 'paused'),
    )
    if (!others.length) return fadeIn
    for (const o of others) this.stop(o.iid, mode === 'cut' ? 0 : time)
    return mode === 'crossfade' && fadeIn <= 0 ? time : fadeIn
  }

  /** fade one instance; a group passes the fade on to everything it is playing */
  private applyFade(iid: string, spec: FadeSpec) {
    const c = this.controls.get(iid)
    if (!c?.handle) return
    if (c.handle instanceof GroupHandle) {
      for (const child of [...c.children]) this.applyFade(child, spec)
      if (spec.stopWhenDone) {
        c.inst.state = 'stopping'
        c.handle.stopped = true
      }
      return
    }
    if (c.handle.fade) c.handle.fade(spec)
    else if (spec.level === undefined && spec.stopWhenDone) c.handle.stop(spec.duration)
    if (spec.stopWhenDone) {
      c.inst.state = 'stopping'
      c.stopped = true
    }
  }

  private isTimeline(ctl: Control): boolean {
    const g = this.d.findCue(ctl.inst.cueId)
    return !!g && isGroupCue(g) && g.mode === 'timeline'
  }

  private targetInstances(targetId: string, exceptIid: string): Instance[] {
    if (!targetId) return this.instances.filter((i) => i.iid !== exceptIid && !i.parentIid)
    return this.instances.filter((i) => i.iid !== exceptIid && i.cueId === targetId)
  }

  /** start the next cue of the sequence (same level) */
  private chainNext(cue: Cue, parentIid: string | null, via: FireVia) {
    if (via === 'preview') return
    const list = this.d.listOf(cue.id)
    if (!list || list.kind === 'cart') return
    const loc = locate(list.cues, cue.id)
    if (!loc) return
    // timeline / playlist / random groups drive their own children
    if (loc.parent && loc.parent.mode !== 'startFirst' && loc.parent.mode !== 'startFirstEnter') return
    for (let i = loc.index + 1; i < loc.siblings.length; i++) {
      const next = loc.siblings[i]
      if (isSkipped(next)) continue
      this.trigger(next, parentIid ? 'child' : 'chain', parentIid)
      return
    }
  }

  private finish(ctl: Control, cue: Cue, via: FireVia) {
    if (ctl.ended) return
    ctl.ended = true
    const inst = ctl.inst
    ctl.prewait?.cancel()
    if (cue.continueMode === 'auto-follow' && via !== 'preview' && !ctl.stopped) this.chainNext(cue, inst.parentIid, via)
    this.remove(inst.iid)
    if (this.duckers.delete(inst.iid)) this.applyDucking(inst.listId)
    if (inst.parentIid) {
      const parent = this.controls.get(inst.parentIid)
      parent?.children.delete(inst.iid)
      parent?.onChildEnd?.(inst)
      this.maybeEndGroup(inst.parentIid)
    } else if (!inst.preview && !inst.fromCart) {
      this.d.played(cue)
    }
  }

  /** instances reported to onAir and not yet to offAir */
  private onAirIds = new Set<string>()

  private remove(iid: string) {
    const ctl = this.controls.get(iid)
    if (ctl && this.onAirIds.delete(iid)) this.d.offAir?.(ctl.inst, ctl.stopped)
    const i = this.instances.findIndex((x) => x.iid === iid)
    if (i >= 0) this.instances.splice(i, 1)
    this.controls.delete(iid)
    this.playlists.delete(iid)
    this.onChange?.()

  }

  // ---------------------------------------------------------------- ducking
  /** cues that duck the others of their list while they play */
  private duckers = new Map<string, { listId: string; gain: number; fade: number }>()

  /** gain + fade an instance should have right now (1 = not ducked) */
  private duckFor(inst: Instance): { gain: number; fade: number } {
    let gain = 1
    let fade = 0.5
    for (const [iid, d] of this.duckers) {
      if (iid === inst.iid || d.listId !== inst.listId) continue
      if (d.gain < gain) {
        gain = d.gain
        fade = d.fade
      }
    }
    return { gain, fade }
  }

  private applyDuckTo(inst: Instance, handle: Handle, fadeOverride?: number) {
    if (!handle.duck || this.duckers.has(inst.iid)) return
    const { gain, fade } = this.duckFor(inst)
    handle.duck(gain, fadeOverride ?? fade)
  }

  private applyDucking(listId: string) {
    const fadeBack = [...this.duckers.values()].find((d) => d.listId === listId)?.fade
    for (const c of this.controls.values()) {
      if (c.inst.listId !== listId || !c.handle) continue
      const { gain, fade } = this.duckFor(c.inst)
      if (!this.duckers.has(c.inst.iid)) c.handle.duck?.(gain, gain === 1 ? (fadeBack ?? fade) : fade)
    }
  }

  // ---------------------------------------------------------------- post-wait
  /** pending post-waits (and zero-delay chains) per group instance, so groups do not end early */
  private pending = new Map<string, number>()
  private allPostWaits = new Set<Timer>()

  private schedulePostWait(ctl: Control, cue: Cue, via: FireVia, delay = cue.postWait) {
    const parent = ctl.inst.parentIid
    if (parent) this.pending.set(parent, (this.pending.get(parent) ?? 0) + 1)
    const done = () => {
      if (parent) this.pending.set(parent, (this.pending.get(parent) ?? 1) - 1)
      this.chainNext(cue, parent, via)
      this.maybeEndGroup(parent)
    }
    const cancel = () => {
      if (parent) this.pending.set(parent, (this.pending.get(parent) ?? 1) - 1)
      this.maybeEndGroup(parent)
    }
    if (delay <= 0) {
      queueMicrotask(() => (ctl.stopped ? cancel() : done()))
      return
    }
    const t: Timer = new Timer(delay, () => {
      ctl.timers.delete(t)
      this.allPostWaits.delete(t)
      done()
    })
    ;(t as Timer & { onCancel?: () => void }).onCancel = cancel
    ctl.timers.add(t)
    this.allPostWaits.add(t)
    t.start()
    if (this.paused) t.pause()
  }

  private cancelPostWaits(timers: Iterable<Timer>) {
    for (const t of [...timers]) {
      if (!this.allPostWaits.has(t)) continue
      this.allPostWaits.delete(t)
      t.cancel()
      ;(t as Timer & { onCancel?: () => void }).onCancel?.()
    }
  }

  // ---------------------------------------------------------------- groups
  private maybeEndGroup(parentIid: string | null) {
    if (!parentIid) return
    const ctl = this.controls.get(parentIid)
    if (!ctl || ctl.ended) return
    const waiting = this.pending.get(parentIid) ?? 0
    if (ctl.children.size === 0 && waiting <= 0 && !(this.groupBusy.get(parentIid)?.() ?? false)) {
      ;(ctl.handle as GroupHandle | null)?.complete()
    }
  }

  /** extra "still busy" checks per group (e.g. playlist with more items) */
  private groupBusy = new Map<string, () => boolean>()

  /** `resume`: a group taken over after a reload (its children are adopted, not fired) */
  private groupHandle(group: GroupCue, ctl: Control, resume?: { elapsed: number; playlist?: PlaylistState }): Handle {
    const kids = () => group.children.filter((c) => !isSkipped(c) && this.d.isArmed(c))
    const iid = ctl.inst.iid
    const h = new GroupHandle(() => {
      for (const child of [...ctl.children]) this.stop(child, 0)
    }, resume?.elapsed ?? 0)
    h.fadeAll = (fade) => {
      for (const child of [...ctl.children]) this.stop(child, fade)
    }
    h.pauseAll = () => ctl.children.forEach((c) => this.pause(c))
    h.resumeAll = () => ctl.children.forEach((c) => this.resume(c))

    h.begin = () => {
      const children = kids()
      if (resume) {
        // its children come back by themselves; a playlist carries on from where it was
        if (group.mode === 'playlist' && resume.playlist) this.runPlaylist(group, ctl, h, children, resume.playlist)
        queueMicrotask(() => this.maybeEndGroup(iid))
        return
      }
      if (!children.length) return h.complete()
      switch (group.mode) {
        case 'timeline':
          // all at once; their pre-waits count from the group start
          for (const c of children) this.fire(c, 'child', iid)
          break
        case 'startFirst':
        case 'startFirstEnter':
          this.trigger(children[0], 'child', iid)
          break
        case 'random': {
          const played = this.randomPlayed.get(group.id) ?? new Set<string>()
          let pool = children.filter((c) => !played.has(c.id) && !this.isRunning(c.id))
          if (!pool.length) {
            played.clear()
            pool = children.filter((c) => !this.isRunning(c.id))
          }
          if (!pool.length) return h.complete()
          const pick = pool[Math.floor((this.d.random ?? Math.random)() * pool.length)]
          played.add(pick.id)
          this.randomPlayed.set(group.id, played)
          this.fire(pick, 'child', iid)
          break
        }
        case 'playlist':
          this.runPlaylist(group, ctl, h, children)
          break
      }
      // nothing actually started (all instant cues) → done
      queueMicrotask(() => this.maybeEndGroup(iid))
    }
    return h
  }

  /** playlist groups: where each one is */
  private playlists = new Map<string, () => PlaylistState>()

  private runPlaylist(group: GroupCue, ctl: Control, h: GroupHandle, children: Cue[], resume?: PlaylistState) {
    const iid = ctl.inst.iid
    let order = group.shuffle ? shuffle(children, this.d.random ?? Math.random) : children
    let index = 0
    let crossfadeStarted = false
    let current: Instance | null = null
    if (resume) {
      const byId = new Map(children.map((c) => [c.id, c]))
      order = resume.order.map((id) => byId.get(id)).filter((c): c is Cue => !!c)
      index = Math.min(resume.index, Math.max(0, order.length - 1))
    }
    /** the item playing: after a reload, the adopted child of that cue */
    const playing = () => (current ??= this.instances.find((x) => x.parentIid === iid && x.cueId === order[index]?.id) ?? null)
    this.playlists.set(iid, () => ({ order: order.map((c) => c.id), index }))
    const playAt = (i: number, fadeIn?: number) => {
      if (i >= order.length) {
        if (!group.loop) return false
        if (group.shuffle) order = shuffle(order, this.d.random ?? Math.random)
        i = 0
      }
      index = i
      crossfadeStarted = false
      const child = order[index]
      const inst = this.fire(fadeIn !== undefined && isMediaCue(child) ? ({ ...child, fadeIn } as Cue) : child, 'child', iid)
      current = inst
      return true
    }
    this.groupBusy.set(iid, () => index < order.length - 1 || group.loop)
    ctl.onChildEnd = (child) => {
      // an adopted item may never have been looked up: it is the one of that cue
      const cur = playing()
      if (cur ? child !== cur : child.cueId !== order[index]?.id) return
      if (!crossfadeStarted && !h.stopped) playAt(index + 1)
    }
    // crossfade: start the next one before the current ends
    h.onTick = () => {
      const now = playing()
      if (!group.crossfade || !now || crossfadeStarted || h.stopped) return
      const left = now.duration > 0 ? now.duration - now.elapsed : Infinity
      if (now.state === 'running' && left <= group.crossfadeTime) {
        crossfadeStarted = true
        const prev = now
        if (playAt(index + 1, group.crossfadeTime)) this.stop(prev.iid, Math.max(0.05, left))
      }
    }
    if (!resume) playAt(0)
  }

  // ---------------------------------------------------------------- transport
  stop(iid: string, fade = 0) {
    const ctl = this.controls.get(iid)
    if (!ctl) return
    const inst = ctl.inst
    ctl.stopped = true
    this.cancelPostWaits(ctl.timers)
    ctl.timers.clear()
    if (!ctl.handle) {
      // still in pre-wait (or instant): just drop it
      this.finishSilently(ctl)
      return
    }
    if (ctl.handle.paused) fade = 0
    inst.state = 'stopping'
    if (ctl.handle instanceof GroupHandle) {
      ctl.handle.stopped = true
      if (fade > 0) ctl.handle.fadeAll?.(fade)
      else ctl.handle.stop()
      if (ctl.children.size === 0) ctl.handle.complete()
      return
    }
    ctl.handle.stop(fade)
  }

  /** stop without running continue/follow chains */
  private finishSilently(ctl: Control) {
    if (ctl.ended) return
    ctl.ended = true
    ctl.prewait?.cancel()
    const inst = ctl.inst
    for (const child of [...ctl.children]) this.stop(child, 0)
    this.remove(inst.iid)
    if (inst.parentIid) {
      this.controls.get(inst.parentIid)?.children.delete(inst.iid)
      this.maybeEndGroup(inst.parentIid)
    }
  }

  pause(iid: string) {
    const ctl = this.controls.get(iid)
    if (!ctl || ctl.inst.state === 'stopping') return
    ctl.prewait?.pause()
    ctl.timers.forEach((t) => t.pause())
    if (ctl.handle instanceof GroupHandle) ctl.handle.pauseAll?.()
    ctl.handle?.pause()
    ctl.inst.state = 'paused'
  }

  resume(iid: string) {
    const ctl = this.controls.get(iid)
    if (!ctl || ctl.inst.state !== 'paused') return
    ctl.timers.forEach((t) => t.resume())
    if (ctl.prewait) {
      ctl.prewait.resume()
      ctl.inst.state = 'prewait'
      return
    }
    if (ctl.handle instanceof GroupHandle) ctl.handle.resumeAll?.()
    ctl.handle?.resume()
    ctl.inst.state = 'running'
  }

  togglePause(iid: string) {
    const i = this.instances.find((x) => x.iid === iid)
    if (!i) return
    if (i.state === 'paused') this.resume(iid)
    else this.pause(iid)
  }

  seek(iid: string, t: number) {
    const ctl = this.controls.get(iid)
    if (!ctl?.handle?.seek || ctl.inst.state === 'stopping') return
    const max = ctl.inst.duration > 0 ? ctl.inst.duration : Infinity
    const to = Math.max(0, Math.min(t, max))
    ctl.handle.seek(to)
    ctl.inst.elapsed = to
  }

  /** stop all instances of a cue */
  stopCue(cueId: string, fade = 0) {
    for (const i of this.instances.filter((x) => x.cueId === cueId)) this.stop(i.iid, fade)
  }

  /** a fade on what a cue has on air (not what is already stopping): a value set from outside */
  fadeCue(cueId: string, spec: FadeSpec) {
    for (const i of this.instances.filter((x) => x.cueId === cueId && x.state !== 'stopping')) this.applyFade(i.iid, spec)
  }

  /** pause all running instances of a cue */
  pauseCue(cueId: string) {
    for (const i of this.running(cueId)) this.pause(i.iid)
  }

  /** resume all paused instances of a cue */
  resumeCue(cueId: string) {
    for (const i of this.running(cueId)) this.resume(i.iid)
  }

  togglePauseCue(cueId: string) {
    for (const i of this.running(cueId)) this.togglePause(i.iid)
  }

  /** leave the loops of every instance of a cue */
  devampCue(cueId: string) {
    for (const i of this.running(cueId)) this.devamp(i.iid, 'cue')
  }

  /** Panic: fade out and stop everything; a second panic during the fade hard-stops */
  panic(fade: number) {
    this.paused = false
    // a pad still down must not start its sound again
    for (const id of [...this.holds.keys()]) this.cancelHold(id)
    // pending chains of cues that already ended must not fire after a panic
    this.cancelPostWaits(this.allPostWaits)
    for (const i of [...this.instances]) if (!i.parentIid) this.stop(i.iid, fade)
    this.onChange?.()
  }

  pauseAll() {
    this.paused = true
    this.allPostWaits.forEach((t) => t.pause())
    for (const i of this.instances) if (!i.parentIid && i.state !== 'stopping') this.pause(i.iid)
    this.onChange?.()
  }

  resumeAll() {
    this.paused = false
    this.allPostWaits.forEach((t) => t.resume())
    for (const i of this.instances) if (!i.parentIid && i.state === 'paused') this.resume(i.iid)
    this.onChange?.()
  }

  load(cue: Cue, time: number) {
    if (!isMediaCue(cue)) return
    const len = Math.max(0, mediaEnd(cue) - cue.startAt)
    const t = time < 0 ? Math.max(0, len + time) : Math.min(time, len)
    this.loaded.set(cue.id, t)
    this.onChange?.()
  }

  /** Reset cue: stop and discard temporary changes */
  resetCue(cue: Cue) {
    this.stopCue(cue.id, 0)
    this.loaded.delete(cue.id)
    if (isGroupCue(cue)) this.randomPlayed.delete(cue.id)
    this.onChange?.()
  }

  /** Reset workspace: hard stop everything and forget runtime state */
  resetAll() {
    this.panic(0)
    this.loaded.clear()
    this.randomPlayed.clear()
    this.onChange?.()
  }

  /** periodic update of elapsed/duration (call ~30 times per second) */
  tick() {
    for (const ctl of this.controls.values()) {
      const i = ctl.inst
      if (ctl.prewait) i.prewaitElapsed = ctl.prewait.elapsed
      const h = ctl.handle
      if (h) {
        h.tick()
        i.elapsed = h.elapsed
        if (i.heldLoop) i.duration = 0
        else if (h.duration > 0) i.duration = h.duration
      }
    }
  }

  /** for "set from target" / relative fades */
  currentLevel(cueId: string): number | undefined {
    const i = this.instances.find((x) => x.cueId === cueId)
    return i ? this.controls.get(i.iid)?.handle?.levelDb : undefined
  }
}

/** container handle for a Group cue: elapsed runs while any child does */
export class GroupHandle implements Handle {
  private watch: Timer
  private done = false
  stopped = false
  onEnded?: () => void
  begin: () => void = () => {}
  onTick?: () => void
  fadeAll?: (fade: number) => void
  pauseAll?: () => void
  resumeAll?: () => void
  private readonly stopChildren: () => void

  constructor(stopChildren: () => void, already = 0) {
    this.stopChildren = stopChildren
    this.watch = new Timer(Infinity, () => {}, already)
  }

  get elapsed() {
    return this.watch.elapsed
  }
  get duration() {
    return 0
  }
  get paused() {
    return this.watch.paused
  }
  async start() {
    this.watch.start()
    this.begin()
  }
  stop() {
    this.stopped = true
    this.stopChildren()
  }
  pause() {
    this.watch.pause()
  }
  resume() {
    this.watch.resume()
  }
  tick() {
    this.onTick?.()
  }
  complete() {
    if (this.done) return
    this.done = true
    this.watch.cancel()
    this.onEnded?.()
  }
}

function shuffle<T>(arr: T[], rnd: () => number): T[] {
  const a = [...arr]
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(rnd() * (i + 1))
    ;[a[i], a[j]] = [a[j], a[i]]
  }
  return a
}
