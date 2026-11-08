/**
 * "Broken cue" checks (QLab shows a red ✕ with the reason).
 * Returns i18n keys + params so the UI can translate them.
 */
import type { Cue, CueList, GroupCue, MediaCue } from '../types'
import { hasTarget, isGroupCue, isMediaCue, mediaEnd, mediaLength } from '../types'
import { walk } from './tree'
import { playsNative } from './engineChoice'

export interface Issue {
  key:
    | 'warn.noFile'
    | 'warn.fileMissing'
    | 'warn.noTarget'
    | 'warn.targetMissing'
    | 'warn.targetType'
    | 'warn.fadeNoParam'
    | 'warn.timelineContinue'
    | 'warn.crossfadeTooLong'
    | 'warn.duplicateNumber'
    | 'warn.emptyGroup'
    | 'warn.badSlices'
    | 'warn.networkIncomplete'
    | 'warn.midiNoFile'
    | 'warn.sysexBad'
    | 'warn.noInput'
    | 'warn.clapWeb'
    | 'warn.webPending'
    | 'warn.webMissing'
  params?: Record<string, string | number>
}

export interface ValidateContext {
  findCue(id: string): Cue | null
  /** files known not to exist (filled asynchronously by the desktop app) */
  missingFiles: Set<string>
  /** a cue whose file is being downloaded from its web page: on its way, not missing */
  downloading?(c: MediaCue): boolean
}

export function validateCue(c: Cue, parent: GroupCue | null, ctx: ValidateContext, numberCount: Map<string, number>): Issue[] {
  const out: Issue[] = []
  if (c.number && (numberCount.get(c.number) ?? 0) > 1) out.push({ key: 'warn.duplicateNumber', params: { n: c.number } })

  if (isMediaCue(c)) {
    const web = c.webSource
    // from a web page: the file comes (back) from there, unless it was a story
    if (web && ctx.downloading?.(c)) {
      /* the file is coming */
    } else if (!c.file && web) out.push({ key: 'warn.webPending', params: { url: web.url } })
    else if (!c.file) out.push({ key: 'warn.noFile' })
    else if (ctx.missingFiles.has(c.file) && web && !web.ephemeral) out.push({ key: 'warn.webMissing', params: { url: web.url } })
    else if (ctx.missingFiles.has(c.file)) out.push({ key: 'warn.fileMissing', params: { file: c.fileName } })
    const end = mediaEnd(c)
    if (c.slices.some((s) => s.time <= c.startAt || (end > 0 && s.time >= end))) out.push({ key: 'warn.badSlices' })
    const counts = [c.firstSlicePlayCount, ...c.slices.map((s) => s.playCount)]
    if (c.slices.length && counts.every((n) => n === 0)) out.push({ key: 'warn.badSlices' })
  }

  // a fade of only a bus's / an input's effects needs no target cue
  const chainOnly = c.type === 'fade' && c.effects.enabled && c.effects.targets.some((x) => x.owner)
  if (hasTarget(c) && !(c.type === 'stop' || c.type === 'pause') && !chainOnly) {
    if (!c.targetId) out.push({ key: 'warn.noTarget' })
  }
  if (hasTarget(c) && c.targetId) {
    const t = ctx.findCue(c.targetId)
    if (!t) out.push({ key: 'warn.targetMissing' })
    else {
      const needsMedia = c.type === 'devamp' || c.type === 'load'
      const fadeable = isMediaCue(t) || t.type === 'text' || t.type === 'group' || t.type === 'mic'
      if ((needsMedia && !isMediaCue(t)) || (c.type === 'fade' && !fadeable)) out.push({ key: 'warn.targetType' })
    }
  }
  if (c.type === 'fade' && !c.level.enabled && !c.pan.enabled && !c.rate.enabled && !c.opacity.enabled && !c.matrix.enabled && !(c.effects.enabled && c.effects.targets.length) && !Object.values(c.geometry).some((p) => p.enabled)) out.push({ key: 'warn.fadeNoParam' })

  if (parent?.mode === 'timeline' && c.continueMode !== 'none') out.push({ key: 'warn.timelineContinue' })
  if (parent?.mode === 'playlist' && parent.crossfade && isMediaCue(c) && mediaLength(c) > 0 && mediaLength(c) <= parent.crossfadeTime)
    out.push({ key: 'warn.crossfadeTooLong' })

  if (isGroupCue(c) && !c.children.length) out.push({ key: 'warn.emptyGroup' })
  if (c.type === 'mic' && !c.input) out.push({ key: 'warn.noInput' })
  // CLAP plugins play only in the desktop engine: an URL, a speed that keeps the pitch or the
  // sound of a video it cannot read plays in the Web Audio one (its built-in effects do, its
  // plugins pass it dry). Same rule as the transport (model/engineChoice)
  if (isMediaCue(c) && c.file && c.effects?.some((s) => s.kind === 'clap') && !playsNative(c, true))
    out.push({ key: 'warn.clapWeb' })
  if (c.type === 'midi' && c.kind === 'file' && !c.file) out.push({ key: 'warn.midiNoFile' })
  else if (c.type === 'midi' && c.kind === 'file' && ctx.missingFiles.has(c.file)) out.push({ key: 'warn.fileMissing', params: { file: c.fileName } })
  if (c.type === 'midi' && c.kind === 'sysex' && !/^\s*f0[\s,]/i.test(c.sysex + ' ')) out.push({ key: 'warn.sysexBad' })
  if (c.type === 'network' && (c.protocol === 'osc' ? !c.host || !c.address : c.protocol === 'udp' ? !c.host || !c.text : !/^https?:\/\/.+/.test(c.url))) out.push({ key: 'warn.networkIncomplete' })
  return out
}

/** issues for every cue of the workspace */
export function validateAll(lists: CueList[], ctx: ValidateContext): Map<string, Issue[]> {
  const numberCount = new Map<string, number>()
  for (const l of lists) walk(l.cues, (c) => void (c.number && numberCount.set(c.number, (numberCount.get(c.number) ?? 0) + 1)))
  const out = new Map<string, Issue[]>()
  for (const l of lists)
    walk(l.cues, (c, parent) => {
      const issues = validateCue(c, parent, ctx, numberCount)
      if (issues.length) out.set(c.id, issues)
    })
  return out
}
