import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'
import type { AudioCue, BusId, Cue, CueList, CueType, GroupCue, ListKind, MediaCue, Show, VideoCue } from '../types'
import { busIds, CART_BUS, FIXED_BUSES, hasFile, hasTarget, isBusId, isGroupCue, isMediaCue, isWebTarget, MAX_BUSES, QUEUE_BUS, WINDOW_TARGET, type OutputKind, AUTO_TARGET, resolveVideoTarget } from '../types'
import { baseName, isImageFile, isVideoFile, uid } from '../utils/format'
import {
  askSaveChanges,
  confirmDialog,
  mediaUrl,
  isTauri,
  openShowFile,
  readShowAt,
  tauriInvoke,
  pickMediaFiles,
  readAutosave,
  readShowBackup,
  saveShowFile,
  setWindowTitle,
  writeAutosave,
  writeSnapshot,
  type PickedFile,
} from '../platform'
import { probeDuration } from '../engine/audioEngine'
import { t, type MessageKey } from '../i18n'
import { createCue, createList, defaultBus, defaultPatch, emptyShow } from '../model/factory'
import { migrateShow } from '../model/migrate'
import { APP_VERSION, compareVersions } from '../version'
import { nextFreeNumber, renumber as renumberNumbers } from '../model/numbering'
import { History } from '../model/history'
import * as tree from '../model/tree'
import { validateAll, type Issue } from '../model/validate'
import { jobOfCue } from '../engine/webMedia'
import { parseCues, pasteProperties, preparePaste, serializeCues, topLevelSelection } from '../model/clipboard'
import { missingFiles as checkMissing } from '../engine/waveform'
import { basename, dirname, isLocalPath, relativeTo, resolveFrom } from '../model/paths'
import { loudnessKey, normalizedTrim } from '../model/loudness'
import { applyTemplate, makeTemplate, passcodeHash } from '../model/templates'

/** how often a timestamped copy of a changed show goes to the backup folder */
const SNAPSHOT_INTERVAL_MS = 5 * 60 * 1000

export const CUE_COLORS = ['', '#e5484d', '#f76b15', '#ffc53d', '#46a758', '#12a594', '#0090ff', '#8e4ec6', '#d6409f', '#8d8d8d']
const COLOR_KEYS = ['none', 'red', 'orange', 'yellow', 'green', 'teal', 'blue', 'purple', 'pink', 'gray']

/** spoken / tooltip name of a cue color ("Rosso"), not its hex code */
export function colorName(hex: string): string {
  const i = CUE_COLORS.indexOf(hex)
  return i < 0 ? hex : t(`color.${COLOR_KEYS[i]}` as MessageKey)
}

export function cueTypeLabel(type: CueType): string {
  return t(`cueType.${type}` as MessageKey)
}

function defaultCueName(type: CueType): string {
  if (type === 'stop') return t('cue.stopAllName')
  if (type === 'memo') return t('cue.memoName')
  return cueTypeLabel(type)
}

const migrateNames = () => ({ cueName: defaultCueName, list: t('list.defaultName'), cart: t('cart.defaultName') })

export type EditMode = 'edit' | 'show'
export type SelectMode = 'single' | 'toggle' | 'range'
/** cue list cells editable in place */
export type InlineField = 'number' | 'name' | 'preWait' | 'duration' | 'postWait'

export const useShowStore = defineStore('show', () => {
  const show = ref<Show>(emptyShow({ show: t('show.defaultName'), list: t('list.defaultName'), cart: t('cart.defaultName') }))
  const filePath = ref<string | null>(null)
  const dirty = ref(false)
  /**
   * the show as last saved / opened (compact JSON): "dirty" = differs from it, so writes
   * that change nothing never mark the show modified. null = restored from an autosave
   * that had unsaved changes: modified until saved.
   */
  let savedJson: string | null = ''
  const selectedIds = ref<string[]>([])
  const lastError = ref<string>('')
  /** a notice for the operator (not an error), shown as a toast */
  const lastInfo = ref<string>('')
  const mode = ref<EditMode>('edit')
  /** runtime-only overrides (QLab "temporary changes"), cleared by Reset */
  const armOverride = ref<Record<string, boolean>>({})
  const targetOverride = ref<Record<string, string>>({})

  const canEdit = computed(() => mode.value === 'edit')

  // ---------- lists ----------
  const lists = computed(() => show.value.lists)
  const activeList = computed<CueList>(() => lists.value.find((l) => l.id === show.value.activeListId) ?? lists.value[0])
  const cues = computed(() => activeList.value.cues)
  const isCart = computed(() => activeList.value.kind === 'cart')
  const rows = computed(() => tree.flattenVisible(cues.value))
  const allCues = computed(() => tree.allCuesOf(lists.value))

  // ---------- buses ----------
  /** buses whose default name is translated (the others get theirs when created) */
  const NAMED_BUSES = ['queue', 'cart', 'bus2', 'bus3', 'bus4']
  /** custom name of a bus, or its default ("Queue", "Instant", "Bus 2", …) */
  function busName(id: BusId): string {
    const custom = show.value.settings.buses[id]?.name.trim()
    if (custom) return custom
    return NAMED_BUSES.includes(id) ? t(`bus.${id}` as MessageKey) : id
  }
  /** the show's buses, in order (all shown in the top bar) */
  const visibleBuses = computed<BusId[]>(() => busIds(show.value.settings))
  const canAddBus = computed(() => visibleBuses.value.length < MAX_BUSES)

  /** a new bus, before Instant; returns its id */
  function addBus(): BusId | null {
    if (!canAddBus.value) return null
    const buses = show.value.settings.buses
    const id = `bus-${uid().slice(0, 8)}`
    const taken = new Set(Object.keys(buses).map(busName))
    let n = Object.keys(buses).filter((b) => b !== CART_BUS).length + 1
    while (taken.has(t('bus.generic', { n }))) n++
    const entries = Object.entries(buses)
    const at = entries.findIndex(([k]) => k === CART_BUS)
    entries.splice(at < 0 ? entries.length : at, 0, [id, { ...defaultBus(show.value.settings.patches[0]?.id), name: t('bus.generic', { n }) }])
    show.value.settings.buses = Object.fromEntries(entries)
    return id
  }

  /** removes a bus; lists, cues and the video default on it go back to their defaults */
  function removeBus(id: BusId) {
    if (FIXED_BUSES.includes(id) || !isBusId(id, show.value.settings)) return
    for (const l of lists.value) if (l.bus === id) l.bus = l.kind === 'cart' ? CART_BUS : QUEUE_BUS
    for (const c of allCues.value) if ('bus' in c && c.bus === id) c.bus = 'auto'
    if (show.value.settings.videoBus === id) show.value.settings.videoBus = 'auto'
    const { [id]: _gone, ...rest } = show.value.settings.buses
    show.value.settings.buses = rest
  }

  // ---------- audio patches ----------
  /** name of an audio patch: its own, or "Patch 1", "Patch 2"… */
  function patchName(id: string): string {
    const ps = show.value.settings.patches
    const i = ps.findIndex((p) => p.id === id)
    return i < 0 ? '' : ps[i].name.trim() || t('patch.n', { n: i + 1 })
  }

  /** a new patch (two outputs on the default device); returns its id */
  function addPatch(): string {
    const ps = show.value.settings.patches
    let n = ps.length + 1
    while (ps.some((p) => p.id === `patch${n}`)) n++
    const p = defaultPatch(`patch${n}`)
    ps.push(p)
    return p.id
  }

  /** removes a patch (never the last one); the buses on it move to the first patch left */
  function removePatch(id: string) {
    const s = show.value.settings
    if (s.patches.length <= 1) return
    s.patches = s.patches.filter((p) => p.id !== id)
    const first = s.patches[0].id
    for (const b of Object.values(s.buses)) if (b.patchId === id) b.patchId = first
    if (s.audition.patchId === id) s.audition.patchId = first
  }

  // ---------- audio inputs ----------
  /** name of an audio input: its own, or "Input 1", … ('' = no such input) */
  function inputName(id: string): string {
    const ins = show.value.settings.inputs
    const i = ins.findIndex((x) => x.id === id)
    return i < 0 ? '' : ins[i].name.trim() || t('input.n', { n: i + 1 })
  }

  /** a new input (mono, first channel of the default input device); returns its id */
  function addInput(): string {
    const ins = show.value.settings.inputs
    let n = ins.length + 1
    while (ins.some((x) => x.id === `in${n}`)) n++
    ins.push({ id: `in${n}`, name: '', device: '', channels: [0] })
    return `in${n}`
  }

  /** removes an input; its Mic cues are left without one (they warn) */
  function removeInput(id: string) {
    const s = show.value.settings
    s.inputs = s.inputs.filter((x) => x.id !== id)
    for (const c of allCues.value) if (c.type === 'mic' && c.input === id) c.input = ''
  }

  // ---------- video buses (output windows, NDI sources, web outputs) ----------
  /** name of a video bus: its own, or "Output window", "Window 2", "NDI 1", "Web output 1"… */
  function targetName(target: string): string {
    const s = show.value.settings
    const w = s.windowOutputs.findIndex((o) => o.id === target)
    if (w >= 0) return s.windowOutputs[w].name.trim() || (w === 0 ? t('insp.targetWindow') : t('out.windowN', { n: w + 1 }))
    const n = s.ndiOutputs.findIndex((o) => o.id === target)
    if (n >= 0) return s.ndiOutputs[n].name.trim() || t('out.ndiN', { n: n + 1 })
    const b = s.obsOutputs.findIndex((o) => o.id === target)
    if (b >= 0) return s.obsOutputs[b].name.trim() || t('out.obsN', { n: b + 1 })
    const i = s.webOutputs.findIndex((o) => o.id === target)
    if (i >= 0) return s.webOutputs[i].name.trim() || t('webOut.default', { n: i + 1 })
    return target
  }

  /** every video bus, windows first, then NDI, then web */
  const videoOutputs = computed<{ id: string; kind: OutputKind; name: string; on: boolean; label: string }[]>(() => {
    const s = show.value.settings
    const item = (o: { id: string; enabled?: boolean }, kind: OutputKind) => {
      const name = targetName(o.id)
      const on = o.enabled !== false
      // in pickers: "Ledwall (off)"
      return { id: o.id, kind, name, on, label: on ? name : t('settings.offLabel', { name }) }
    }
    return [...s.windowOutputs.map((o) => item(o, 'window')), ...s.ndiOutputs.map((o) => item(o, 'ndi')), ...s.obsOutputs.map((o) => item(o, 'obs')), ...s.webOutputs.map((o) => item(o, 'web'))]
  })

  function addWebOutput(): string {
    const id = `out-${uid().slice(0, 6)}`
    show.value.settings.webOutputs.push({ id, name: '' })
    return id
  }

  function addWindowOutput(): string {
    const id = `win-${uid().slice(0, 6)}`
    show.value.settings.windowOutputs.push({ id, name: '' })
    return id
  }

  function addNdiOutput(): string {
    const id = `ndi-${uid().slice(0, 6)}`
    show.value.settings.ndiOutputs.push({ id, name: '', width: 1920, height: 1080, fps: 25 })
    return id
  }

  function addObsOutput(): string {
    const id = `obs-${uid().slice(0, 6)}`
    show.value.settings.obsOutputs.push({ id, name: '', width: 1920, height: 1080, fps: 30 })
    return id
  }

  /** what a native audio device id stands for, when it is one of the app's own */
  function virtualDeviceName(device: string): string | null {
    const m = /^virtual:(web|obs|daw):(.+)$/.exec(device)
    if (!m) return null
    if (m[1] === 'daw') return `${t('device.daw')} · ${busName(m[2])}`
    return t(m[1] === 'web' ? 'device.webOutput' : 'device.obsSource', { name: targetName(m[2]) })
  }

  /** removes a video bus (never the last one): cues on it (and the default) go to the first other one */
  function removeVideoOutput(id: string) {
    const s = show.value.settings
    if (videoOutputs.value.length <= 1) return
    s.windowOutputs = s.windowOutputs.filter((o) => o.id !== id)
    s.ndiOutputs = s.ndiOutputs.filter((o) => o.id !== id)
    s.obsOutputs = s.obsOutputs.filter((o) => o.id !== id)
    s.webOutputs = s.webOutputs.filter((o) => o.id !== id)
    const to = videoOutputs.value[0]?.id ?? WINDOW_TARGET
    for (const c of allCues.value) if ((c.type === 'video' || c.type === 'text') && c.target === id) c.target = to
    if (s.videoTarget === id) s.videoTarget = to
    // a list on it goes back to the show's default
    for (const l of lists.value) if (l.videoTarget === id) delete l.videoTarget
  }
  const removeWebOutput = removeVideoOutput

  function setActiveList(id: string) {
    if (lists.value.some((l) => l.id === id)) {
      show.value.activeListId = id
      selectedIds.value = []
    }
  }

  function addList(kind: ListKind) {
    if (!canEdit.value) return
    const n = lists.value.filter((l) => l.kind === kind).length + 1
    const l = createList(kind, `${kind === 'cart' ? t('cart.defaultName') : t('list.defaultName')} ${n}`)
    lists.value.push(l)
    setActiveList(l.id)
  }

  function renameList(id: string, name: string) {
    const l = lists.value.find((x) => x.id === id)
    if (l && canEdit.value) l.name = name
  }

  async function deleteList(id: string) {
    if (!canEdit.value || lists.value.length <= 1) return
    const l = lists.value.find((x) => x.id === id)
    if (!l) return
    if (l.cues.length && !(await confirmDialog(t('list.confirmDelete', { name: l.name })))) return
    show.value.lists = lists.value.filter((x) => x.id !== id)
    if (show.value.activeListId === id) show.value.activeListId = show.value.lists[0].id
  }

  /** moves a list / cart tab to position `index` (counted before the move) */
  function moveList(id: string, index: number) {
    if (!canEdit.value) return
    const arr = show.value.lists
    const i = arr.findIndex((l) => l.id === id)
    if (i < 0) return
    const to = Math.max(0, Math.min(arr.length, index))
    // dropping just before / after itself changes nothing
    if (to === i || to === i + 1) return
    const [l] = arr.splice(i, 1)
    arr.splice(to > i ? to - 1 : to, 0, l)
  }

  // ---------- lookup ----------
  /** id → cue + list; first occurrence wins (same as a depth-first search) */
  const cueIndex = computed(() => {
    const m = new Map<string, { cue: Cue; list: CueList }>()
    for (const l of lists.value)
      tree.walk(l.cues, (c) => {
        if (!m.has(c.id)) m.set(c.id, { cue: c, list: l })
      })
    return m
  })

  function cueById(id: string): Cue | null {
    return cueIndex.value.get(id)?.cue ?? null
  }

  function listOfCue(id: string): CueList | null {
    return cueIndex.value.get(id)?.list ?? null
  }

  /** armed state including runtime Arm/Disarm cues */
  function isArmed(c: Cue): boolean {
    return armOverride.value[c.id] ?? c.armed
  }

  /** target including runtime Target cues */
  /** "Automatic (Ledwall)": the label of a cue's / list's automatic video output */
  function autoTargetLabel(list: CueList | null | undefined): string {
    return t('insp.targetAuto', { name: targetName(resolveVideoTarget(AUTO_TARGET, list, show.value.settings)) })
  }

  /** the video output a Video / Text cue plays on now ("Automatic" resolved: its list's, else the show's) */
  function videoTargetOf(c: Cue): string {
    if (c.type !== 'video' && c.type !== 'text') return ''
    return resolveVideoTarget(c.target, listOfCue(c.id), show.value.settings)
  }

  function targetOf(c: Cue): string {
    if (!hasTarget(c)) return ''
    return targetOverride.value[c.id] ?? c.targetId
  }

  const selected = computed<Cue | null>(() => (selectedIds.value.length === 1 ? cueById(selectedIds.value[0]) : null))
  const playheadId = computed(() => activeList.value.playheadId)
  const playheadCue = computed(() => (playheadId.value ? cueById(playheadId.value) : null))

  // ---------- numbering ----------
  function usedNumbers(except?: Set<string>): Set<string> {
    const s = new Set<string>()
    for (const c of allCues.value) if (c.number && !except?.has(c.id)) s.add(c.number)
    return s
  }

  /** number for a cue inserted after `afterId` in the active list */
  function numberAfter(afterId: string | null, flatCues?: Cue[], used?: Set<string>): string {
    if (!show.value.settings.autoNumber) return ''
    const flat = flatCues ?? tree.flattenAll(cues.value).map((r) => r.cue)
    const idx = afterId ? flat.findIndex((c) => c.id === afterId) : flat.length - 1
    const prev = [...flat.slice(0, idx + 1)].reverse().find((c) => c.number)?.number
    const next = flat.slice(idx + 1).find((c) => c.number)?.number
    return nextFreeNumber(used ?? usedNumbers(), prev, next)
  }

  function isNumberTaken(num: string, exceptId: string): boolean {
    return !!num && allCues.value.some((c) => c.id !== exceptId && c.number === num)
  }

  function renumberCues(opts: { start: number; increment: number; selectedOnly: boolean }) {
    if (!canEdit.value) return
    const target = tree
      .flattenAll(cues.value)
      .map((r) => r.cue)
      .filter((c) => !opts.selectedOnly || selectedIds.value.includes(c.id))
    const ids = new Set(target.map((c) => c.id))
    const nums = renumberNumbers(
      target.map((c) => c.number),
      usedNumbers(ids),
      opts.start,
      opts.increment,
    )
    target.forEach((c, i) => (c.number = nums[i]))
  }

  // ---------- insertion ----------
  /** where new cues go: after the last selected cue, at its level */
  function insertionPoint(): { siblings: Cue[]; index: number; afterId: string | null } {
    const sel = selectedIds.value.map((id) => tree.locate(cues.value, id)).filter((l): l is tree.Located => !!l)
    if (sel.length) {
      const last = sel.sort((a, b) => a.index - b.index)[sel.length - 1]
      // selected expanded group: insert inside it
      if (isGroupCue(last.cue) && !last.cue.collapsed && sel.length === 1) return { siblings: last.cue.children, index: last.cue.children.length, afterId: last.cue.children.at(-1)?.id ?? last.cue.id }
      return { siblings: last.siblings, index: last.index + 1, afterId: lastDescendantId(last.cue) }
    }
    return { siblings: cues.value, index: cues.value.length, afterId: tree.flattenAll(cues.value).at(-1)?.cue.id ?? null }
  }

  function lastDescendantId(c: Cue): string {
    let cur = c
    while (isGroupCue(cur) && cur.children.length) cur = cur.children[cur.children.length - 1]
    return cur.id
  }

  function firstFreeCell(list: CueList): { r: number; c: number } {
    for (let r = 0; r < list.rows; r++)
      for (let c = 0; c < list.cols; c++) if (!list.cues.some((q) => q.cartPos?.r === r && q.cartPos?.c === c)) return { r, c }
    list.rows = Math.min(15, list.rows + 1)
    return { r: list.rows - 1, c: 0 }
  }

  function placeNew(cue: Cue, at?: { r: number; c: number }, point?: ReturnType<typeof insertionPoint>) {
    if (isCart.value) {
      if (isGroupCue(cue)) return false // carts cannot contain groups (QLab)
      cue.cartPos = at ?? firstFreeCell(activeList.value)
      cue.continueMode = 'none'
      cues.value.push(cue)
      return true
    }
    const p = point ?? insertionPoint()
    p.siblings.splice(p.index, 0, cue)
    return true
  }

  function addCue(type: CueType, at?: { r: number; c: number }): Cue | null {
    if (!canEdit.value) return null
    const p = insertionPoint()
    const flat = tree.flattenAll(cues.value).map((r) => r.cue)
    const cue = withCueDefaults(createCue(type, isCart.value ? '' : numberAfter(p.afterId, flat), defaultCueName))
    if (isCart.value) cue.number = nextFreeNumber(usedNumbers())
    // sensible default target: the closest media cue above
    if (hasTarget(cue)) {
      const ip = p.afterId
      const upTo = ip ? flat.slice(0, flat.findIndex((c) => c.id === ip) + 1) : flat
      const prevMedia = [...upTo].reverse().find(isMediaCue)
      if (prevMedia && type !== 'stop') {
        cue.targetId = prevMedia.id
        if (type === 'fade') cue.name = t('cue.fadeOutName', { name: prevMedia.name })
      }
    }
    if (!placeNew(cue, at, p)) return null
    selectedIds.value = [cue.id]
    if (!activeList.value.playheadId && !isCart.value) activeList.value.playheadId = cue.id
    return cue
  }

  /** workspace defaults for new cues: video / text destination, video sound output */
  /** a new cue's settings: the show's (video on "Automatic": the list's output), then its type's template */
  function withCueDefaults(cue: Cue, list: CueList = activeList.value): Cue {
    const s = show.value.settings
    if (cue.type === 'video' || cue.type === 'text') cue.target = AUTO_TARGET
    if (cue.type === 'video') cue.bus = s.videoBus === 'embed' && !isWebTarget(resolveVideoTarget(AUTO_TARGET, list, s), s) ? 'auto' : s.videoBus
    // the type's template, if the show has one
    return applyTemplate(cue, s.templates?.[cue.type])
  }

  // ---------- templates ----------
  /** `c` becomes the template of its type (new cues of that type start from it) */
  function setTemplate(c: Cue) {
    if (!canEdit.value) return
    const s = show.value.settings
    s.templates = { ...(s.templates ?? {}), [c.type]: makeTemplate(c) }
    lastInfo.value = t('tpl.set', { type: cueTypeLabel(c.type) })
  }

  function clearTemplate(type: CueType) {
    if (!canEdit.value || !show.value.settings.templates?.[type]) return
    const { [type]: _gone, ...rest } = show.value.settings.templates
    show.value.settings.templates = rest
    lastInfo.value = t('tpl.cleared', { type: cueTypeLabel(type) })
  }

  // ---------- workspace passcode ----------
  /** the passcode dialog is open (asked to leave Show mode) */
  const passcodePrompt = ref(false)
  const hasPasscode = computed(() => !!show.value.settings.passcodeHash)

  /** Edit mode, or the passcode dialog first */
  function requestEdit() {
    if (canEdit.value) return
    if (hasPasscode.value) passcodePrompt.value = true
    else setMode('edit')
  }

  /** the passcode typed: right = Edit mode */
  async function unlock(code: string): Promise<boolean> {
    if ((await passcodeHash(code)) !== show.value.settings.passcodeHash) return false
    passcodePrompt.value = false
    setMode('edit')
    return true
  }

  /** sets ('' = removes) the passcode; Edit mode only */
  async function setPasscode(code: string) {
    if (!canEdit.value) return
    show.value.settings.passcodeHash = code ? await passcodeHash(code) : ''
  }

  /** new audio/video cue for a picked file; the duration is probed in the background */
  function mediaCueFromFile(f: PickedFile, forceType: 'audio' | 'video' | undefined, number: string): AudioCue | VideoCue {
    const type = forceType ?? (isVideoFile(f.name) ? 'video' : 'audio')
    const cue = withCueDefaults(createCue(type, number, defaultCueName)) as AudioCue | VideoCue
    cue.file = f.file
    cue.fileName = f.name
    cue.name = baseName(f.name)
    // a still picture: no length, no sound
    if (isImageFile(f.name)) return cue
    probeDuration(mediaUrl(f.file), type === 'video').then((d) => {
      const c = cueById(cue.id)
      if (c && isMediaCue(c)) c.fileDuration = d
    })
    probeChannels(cue)
    return cue
  }

  /**
   * channels of a media cue's file (desktop app, local files): its matrix has one row each.
   * Asked once per file; the answer goes to every cue still on that file.
   */
  const channelsAsked = new Set<string>()
  function probeChannels(cue: MediaCue) {
    const file = cue.file
    if (!isTauri || !isLocalPath(file) || channelsAsked.has(file)) return
    channelsAsked.add(file)
    tauriInvoke<number>('media_channels', { path: file })
      .then((n) => {
        if (!(n > 0)) return
        for (const c of allCues.value) if (isMediaCue(c) && c.file === file) c.fileChannels = n
      })
      .catch(() => channelsAsked.delete(file))
  }

  /**
   * Quick add from a cart cell: places the files in `list` (first one at `at`)
   * without switching the active list, e.g. from the cart docked at the bottom.
   */
  function addMediaToCart(list: CueList, files: PickedFile[], at: { r: number; c: number }): Cue[] {
    if (!canEdit.value || list.kind !== 'cart') return []
    const used = usedNumbers()
    return files.map((f, i) => {
      const cue = mediaCueFromFile(f, undefined, nextFreeNumber(used))
      used.add(cue.number)
      cue.cartPos = i === 0 ? at : firstFreeCell(list)
      cue.continueMode = 'none'
      list.cues.push(cue)
      return cue
    })
  }

  async function addMediaFiles(files: PickedFile[], forceType?: 'audio' | 'video', at?: { r: number; c: number }) {
    if (!canEdit.value) return
    const added: Cue[] = []
    const used = usedNumbers()
    for (const [i, f] of files.entries()) {
      const cue = mediaCueFromFile(f, forceType, isCart.value ? nextFreeNumber(used) : numberAfter(insertionPoint().afterId, undefined, used))
      if (cue.number) used.add(cue.number)
      placeNew(cue, i === 0 ? at : undefined)
      selectedIds.value = [cue.id]
      added.push(cue)
    }
    if (added.length) {
      selectedIds.value = added.map((c) => c.id)
      if (!activeList.value.playheadId && !isCart.value) activeList.value.playheadId = added[0].id
    }
  }

  /**
   * new audio/video cues for web pages (YouTube, Instagram, TikTok…): placed now with their
   * link and no file yet; engine/webMedia downloads the files and sets them. `cart`: into
   * that cart from that slot on (a slot's menu, also the docked cart), else where new cues go
   */
  function addWebCues(urls: string[], type: 'audio' | 'video', cart?: { listId: string; at: { r: number; c: number } }): MediaCue[] {
    if (!canEdit.value) return []
    const into = cart ? lists.value.find((l) => l.id === cart.listId && l.kind === 'cart') : undefined
    if (cart && !into) return []
    const used = usedNumbers()
    const added: MediaCue[] = []
    for (const [i, url] of urls.entries()) {
      const cue = withCueDefaults(createCue(type, into || isCart.value ? nextFreeNumber(used) : numberAfter(insertionPoint().afterId, undefined, used), defaultCueName), into ?? activeList.value) as MediaCue
      if (cue.number) used.add(cue.number)
      cue.webSource = { url, site: '', id: '', title: '' }
      cue.name = url.replace(/^https?:\/\/(www\.)?/i, '')
      if (into) {
        cue.cartPos = i === 0 && cart ? cart.at : firstFreeCell(into)
        cue.continueMode = 'none'
        into.cues.push(cue)
      } else placeNew(cue)
      added.push(cue)
    }
    if (added.length) {
      selectedIds.value = added.map((c) => c.id)
      if (!into && !activeList.value.playheadId && !isCart.value) activeList.value.playheadId = added[0].id
    }
    return added
  }

  async function setCueFile(cue: MediaCue, f: PickedFile) {
    cue.file = f.file
    cue.fileName = f.name
    if (!cue.name || cue.name === cueTypeLabel(cue.type)) cue.name = baseName(f.name)
    cue.fileChannels = 0
    if (isImageFile(f.name)) {
      cue.fileDuration = 0
      return
    }
    probeChannels(cue)
    cue.fileDuration = await probeDuration(mediaUrl(f.file), cue.type === 'video')
  }

  // ---------- removal / structure ----------
  function clearDanglingTargets(removed: Set<string>) {
    for (const c of allCues.value) {
      if (hasTarget(c) && removed.has(c.targetId)) c.targetId = ''
      if (c.type === 'target' && removed.has(c.newTargetId)) c.newTargetId = ''
    }
  }

  function fixPlayhead(list: CueList, fallbackAfter?: string) {
    if (list.kind === 'cart') {
      list.playheadId = null
      return
    }
    if (list.playheadId && tree.findCue(list.cues, list.playheadId)) return
    const stops = tree.playheadStops(list.cues)
    list.playheadId = (fallbackAfter && stops.find((s) => s.id === fallbackAfter)?.id) || stops[0]?.id || null
  }

  /** remove one cue anywhere (also used by "auto-remove played", allowed in show mode) */
  function removeCue(id: string) {
    const list = listOfCue(id)
    if (!list) return
    const wasPlayhead = list.playheadId === id
    const next = wasPlayhead ? tree.playheadAfterGo(list.cues, id) : null
    tree.removeCue(list.cues, id)
    clearDanglingTargets(new Set([id]))
    selectedIds.value = selectedIds.value.filter((x) => x !== id)
    if (wasPlayhead) list.playheadId = next?.id ?? null
    fixPlayhead(list)
  }

  function deleteSelected() {
    if (!canEdit.value || !selectedIds.value.length) return
    const flat = tree.flattenVisible(cues.value).map((r) => r.cue.id)
    const firstIdx = Math.min(...selectedIds.value.map((id) => flat.indexOf(id)).filter((i) => i >= 0))
    const removed = new Set<string>()
    for (const id of selectedIds.value) {
      const c = tree.removeCue(cues.value, id)
      if (c) tree.walk([c], (x) => void removed.add(x.id))
    }
    clearDanglingTargets(removed)
    const after = tree.flattenVisible(cues.value)
    const next = after[Math.min(firstIdx, after.length - 1)]?.cue
    selectedIds.value = next ? [next.id] : []
    if (activeList.value.playheadId && removed.has(activeList.value.playheadId)) activeList.value.playheadId = next?.id ?? null
    fixPlayhead(activeList.value)
  }

  function duplicateSelected() {
    if (!canEdit.value) return
    const locs = selectedIds.value.map((id) => tree.locate(cues.value, id)).filter((l): l is tree.Located => !!l)
    if (!locs.length) return
    locs.sort((a, b) => b.index - a.index)
    // copied together, as Paste does: new ids, targets between the duplicated cues follow the
    // copies (a Fade in a duplicated group fades the copy, not the original), numbers and
    // hotkeys left empty (numbered below)
    const fresh = preparePaste(
      locs.map((l) => l.cue),
      { cueExists: () => true, numberTaken: () => true, hotkeyTaken: () => true },
    )
    const copies: Cue[] = []
    for (const [k, l] of locs.entries()) {
      const copy = fresh[k]
      if (isCart.value) {
        copy.cartPos = firstFreeCell(activeList.value)
        cues.value.push(copy)
      } else l.siblings.splice(l.index + 1, 0, copy)
      copies.unshift(copy)
    }
    // the order does not change while numbering: flatten and collect used numbers once
    const flat = tree.flattenAll(cues.value).map((r) => r.cue)
    const pos = new Map(flat.map((f, i) => [f.id, i]))
    const used = usedNumbers()
    for (const c of copies)
      tree.walk([c], (x) => {
        if (isCart.value) x.number = nextFreeNumber(used)
        else {
          const i = pos.get(x.id) ?? -1
          x.number = numberAfter(i > 0 ? flat[i - 1].id : null, flat, used)
        }
        if (x.number) used.add(x.number)
      })
    selectedIds.value = copies.map((c) => c.id)
  }

  // ---------- clipboard ----------
  /** the cues last copied or cut in this window (kept when another show is opened) */
  const clipboard = ref<Cue[]>([])

  /** copies the selection; returns the text for the system clipboard (null = nothing selected) */
  function copySelected(): string | null {
    const sel = topLevelSelection(cues.value, selectedIds.value)
    if (!sel.length) return null
    clipboard.value = JSON.parse(JSON.stringify(sel))
    return serializeCues(sel)
  }

  function cutSelected(): string | null {
    if (!canEdit.value) return null
    const text = copySelected()
    if (text) deleteSelected()
    return text
  }

  /**
   * pastes after the selection: cues from the system clipboard text if it holds
   * CueRider cues (e.g. copied in another window), otherwise the last copied cues
   */
  function paste(systemText = '') {
    if (!canEdit.value) return
    const fromSystem = parseCues(systemText, migrateNames())
    if (fromSystem?.length) clipboard.value = fromSystem
    let source = clipboard.value
    if (!source.length) return
    if (isCart.value) {
      // carts cannot contain groups (QLab)
      source = source.filter((c) => !isGroupCue(c))
      if (source.length < clipboard.value.length) lastError.value = t('clip.noGroupsInCart')
      if (!source.length) return
    }
    const used = usedNumbers()
    const hotkeys = new Set(allCues.value.map((c) => c.triggers.hotkey).filter(Boolean))
    const copies = preparePaste(source, { cueExists: (id) => !!cueById(id), numberTaken: (n) => used.has(n), hotkeyTaken: (hk) => hotkeys.has(hk) })
    if (isCart.value) {
      for (const c of copies) {
        c.cartPos = firstFreeCell(activeList.value)
        c.continueMode = 'none'
        if (!c.number) c.number = nextFreeNumber(used)
        used.add(c.number)
        cues.value.push(c)
      }
    } else {
      const p = insertionPoint()
      p.siblings.splice(p.index, 0, ...copies)
      // cues whose number was taken get the next free one, like new cues
      const flat = tree.flattenAll(cues.value).map((r) => r.cue)
      const pos = new Map(flat.map((f, i) => [f.id, i]))
      for (const c of copies)
        tree.walk([c], (x) => {
          if (x.number) return void used.add(x.number)
          const i = pos.get(x.id) ?? -1
          x.number = numberAfter(i > 0 ? flat[i - 1].id : null, flat, used)
          if (x.number) used.add(x.number)
        })
      fixPlayhead(activeList.value)
    }
    selectedIds.value = copies.map((c) => c.id)
  }

  /** "Paste cue properties": the chosen groups from the first copied cue onto every selected cue */
  function pastePropertiesToSelected(groupKeys: string[]): number {
    const src = clipboard.value[0]
    if (!canEdit.value || !src || !groupKeys.length) return 0
    let changed = 0
    for (const id of selectedIds.value) {
      const c = cueById(id)
      if (c && pasteProperties(src, c, groupKeys)) changed++
    }
    return changed
  }

  function prevFlatId(id: string): string | null {
    const flat = tree.flattenAll(cues.value).map((r) => r.cue.id)
    const i = flat.indexOf(id)
    return i > 0 ? flat[i - 1] : null
  }

  /** "new cue" button / shortcut: media types ask for files, Group wraps the selection if there is one */
  async function newCueOfType(type: CueType) {
    if (!canEdit.value) return
    if (type === 'audio' || type === 'video') {
      const files = await pickMediaFiles(type)
      if (files.length) addMediaFiles(files, type)
    } else if (type === 'group' && selectedIds.value.length) groupSelected()
    else addCue(type)
  }

  /** Ctrl+0 with a selection: wrap it in a new Group cue */
  function groupSelected(): GroupCue | null {
    if (!canEdit.value || isCart.value || !selectedIds.value.length) return null
    const g = createCue('group', '', defaultCueName) as GroupCue
    const first = selectedIds.value.map((id) => tree.locate(cues.value, id)).filter(Boolean)[0]
    if (!tree.groupCues(cues.value, selectedIds.value, g)) {
      lastError.value = t('list.groupSameLevel')
      return null
    }
    g.number = numberAfter(first ? prevFlatId(g.id) : null)
    selectedIds.value = [g.id]
    return g
  }

  function ungroupSelected() {
    if (!canEdit.value) return
    for (const id of selectedIds.value) tree.ungroup(cues.value, id)
  }

  function moveCues(ids: string[], refId: string | null, where: 'before' | 'after' | 'inside') {
    if (!canEdit.value) return
    tree.moveCues(cues.value, ids, refId, where)
  }

  function moveSelectedBy(delta: number) {
    if (!canEdit.value || selectedIds.value.length !== 1) return
    const loc = tree.locate(cues.value, selectedIds.value[0])
    if (!loc) return
    const j = loc.index + delta
    if (j < 0 || j >= loc.siblings.length) return
    loc.siblings.splice(loc.index, 1)
    loc.siblings.splice(j, 0, loc.cue)
  }

  // ---------- cart ----------
  function cueAtCell(list: CueList, r: number, c: number): Cue | undefined {
    return list.cues.find((q) => q.cartPos?.r === r && q.cartPos?.c === c)
  }

  /** move a cart cue to a cell, swapping with whatever is there */
  function moveInCart(id: string, r: number, c: number) {
    if (!canEdit.value) return
    const cue = activeList.value.cues.find((q) => q.id === id)
    if (!cue) return
    const other = cueAtCell(activeList.value, r, c)
    if (other && other !== cue) other.cartPos = cue.cartPos ? { ...cue.cartPos } : firstFreeCell(activeList.value)
    cue.cartPos = { r, c }
  }

  function resizeCart(rowsN: number, colsN: number) {
    const l = activeList.value
    if (l.kind !== 'cart' || !canEdit.value) return
    l.rows = Math.max(1, Math.min(15, rowsN))
    l.cols = Math.max(1, Math.min(15, colsN))
    // cues outside the new grid move to free cells
    for (const q of l.cues) if (!q.cartPos || q.cartPos.r >= l.rows || q.cartPos.c >= l.cols) q.cartPos = undefined
    for (const q of l.cues) if (!q.cartPos) q.cartPos = firstFreeCell(l)
  }

  // ---------- selection & playhead ----------
  function select(id: string, how: SelectMode = 'single') {
    if (how === 'toggle') {
      selectedIds.value = selectedIds.value.includes(id) ? selectedIds.value.filter((x) => x !== id) : [...selectedIds.value, id]
    } else if (how === 'range' && selectedIds.value.length) {
      const flat = rows.value.map((r) => r.cue.id)
      const a = flat.indexOf(selectedIds.value[selectedIds.value.length - 1])
      const b = flat.indexOf(id)
      const [lo, hi] = a < b ? [a, b] : [b, a]
      selectedIds.value = flat.slice(lo, hi + 1)
    } else selectedIds.value = [id]
  }

  /** show a cue found by search: its list becomes active, its groups open, it gets selected */
  function reveal(id: string, withPlayhead = false) {
    const list = listOfCue(id)
    if (!list) return
    if (list.id !== show.value.activeListId) setActiveList(list.id)
    let loc = tree.locate(list.cues, id)
    while (loc?.parent) {
      loc.parent.collapsed = false
      loc = tree.locate(list.cues, loc.parent.id)
    }
    selectedIds.value = [id]
    if (withPlayhead && list.kind === 'list') list.playheadId = id
  }

  /** cell being edited in the cue list (double-click / F2); null = none */
  const inlineEdit = ref<{ id: string; field: InlineField } | null>(null)

  function moveSelection(delta: number) {
    const flat = rows.value.map((r) => r.cue.id)
    if (!flat.length) return
    const cur = flat.indexOf(selectedIds.value[selectedIds.value.length - 1] ?? '')
    const i = cur < 0 ? 0 : Math.max(0, Math.min(flat.length - 1, cur + delta))
    selectedIds.value = [flat[i]]
  }

  function setPlayhead(id: string | null, list: CueList = activeList.value) {
    if (list.kind === 'cart') return
    list.playheadId = id
  }

  function movePlayhead(delta: number) {
    const stops = tree.playheadStops(cues.value)
    if (!stops.length) return
    const cur = stops.findIndex((c) => c.id === playheadId.value)
    const i = cur < 0 ? 0 : Math.max(0, Math.min(stops.length - 1, cur + delta))
    setPlayhead(stops[i].id)
    selectedIds.value = [stops[i].id]
  }

  /** "=" / "-": jump to the next / previous cue sequence (first cue after a chain) */
  function movePlayheadSequence(delta: number) {
    const stops = tree.playheadStops(cues.value)
    const seqStarts = stops.filter((c, i) => {
      if (i === 0) return true
      const loc = tree.locate(cues.value, c.id)
      if (!loc || loc.index === 0) return true
      return loc.siblings[loc.index - 1].continueMode === 'none'
    })
    if (!seqStarts.length) return
    const curIdx = stops.findIndex((c) => c.id === playheadId.value)
    const target =
      delta > 0
        ? seqStarts.find((s) => stops.indexOf(s) > curIdx)
        : [...seqStarts].reverse().find((s) => stops.indexOf(s) < curIdx)
    if (target) {
      setPlayhead(target.id)
      selectedIds.value = [target.id]
    }
  }

  // ---------- show mode ----------
  function setMode(m: EditMode) {
    mode.value = m
  }

  function resetRuntimeOverrides() {
    armOverride.value = {}
    targetOverride.value = {}
  }

  // ---------- broken cues ----------
  /** media files reported missing by the desktop app */
  const missingFiles = ref(new Set<string>())
  const issues = computed<Map<string, Issue[]>>(() => validateAll(lists.value, { findCue: cueById, missingFiles: missingFiles.value, downloading: (c) => !!jobOfCue(c) }))
  const issueCount = computed(() => issues.value.size)

  /** re-check media files on disk (desktop app): when files change and every 30 s */
  async function refreshMissingFiles() {
    const paths = [...new Set(allCues.value.filter(hasFile).map((c) => c.file))]
    try {
      const missing = await checkMissing(paths)
      if ([...missing].join() !== [...missingFiles.value].join()) missingFiles.value = missing
    } catch {
      /* ignore */
    }
  }
  watch(() => allCues.value.filter(hasFile).map((c) => c.file).join('|'), refreshMissingFiles)
  setInterval(refreshMissingFiles, 30000)

  // ---------- undo / redo ----------
  /**
   * the show's content: what undo and the "modified" mark look at. The lists' playheads are
   * left out: a GO moves them and is not an edit (they are still saved with the show)
   */
  const withoutPlayhead = (key: string, v: unknown) => (key === 'playheadId' ? undefined : v)
  const contentNow = () => JSON.stringify(show.value, withoutPlayhead)
  const history = new History(contentNow())
  let restoring = false
  let historyTimer: ReturnType<typeof setTimeout> | null = null

  function applySnapshot(json: string | null) {
    if (!json) return
    restoring = true
    const ids = selectedIds.value
    // the playheads stay where the operator left them (snapshots do not carry them)
    const heads = new Map(show.value.lists.map((l) => [l.id, l.playheadId]))
    show.value = JSON.parse(json)
    for (const l of show.value.lists) {
      l.playheadId = heads.get(l.id) ?? null
      fixPlayhead(l)
    }
    selectedIds.value = ids.filter((id) => cueById(id))
    queueMicrotask(() => (restoring = false))
  }

  function undo() {
    if (!canEdit.value) return
    // read now: an edit of this very moment may not have reached the watcher yet
    if (historyTimer) flushHistory(contentNow())
    applySnapshot(history.undo())
  }
  function redo() {
    if (!canEdit.value) return
    applySnapshot(history.redo())
  }
  function flushHistory(json = contentJson()) {
    if (historyTimer) clearTimeout(historyTimer)
    historyTimer = null
    history.record(json)
  }

  /**
   * the show as compact JSON, made once per edit for the timers that need it: a burst of
   * edits (a fader dragged) is not serialized once per change. `showJson`: all of it
   * (autosave, snapshots); `contentJson`: without the playheads (history, the dirty check).
   * Only for timers: they run after the watcher has counted every edit
   */
  let edits = 0
  let jsonCache: { at: number; json: string } | null = null
  let contentCache: { at: number; json: string } | null = null
  function showJson(): string {
    if (jsonCache?.at !== edits) jsonCache = { at: edits, json: JSON.stringify(show.value) }
    return jsonCache.json
  }
  function contentJson(): string {
    if (contentCache?.at !== edits) contentCache = { at: edits, json: contentNow() }
    return contentCache.json
  }

  // ---------- file ops ----------
  /**
   * the show as saved at `path`: every local media file also gets its path relative to
   * the show's folder. `replace` swaps file paths first (Collect media).
   */
  function serializeFor(path: string, replace?: Map<string, string>): string {
    const copy = JSON.parse(JSON.stringify(show.value)) as Show
    copy.savedWith = APP_VERSION
    const dir = path && isTauri ? dirname(path) : ''
    for (const l of copy.lists)
      tree.walk(l.cues, (c) => {
        if (!hasFile(c)) return
        const moved = replace?.get(c.file)
        if (moved) c.file = moved
        const rel = dir && isLocalPath(c.file) ? relativeTo(dir, c.file) : null
        if (rel) c.fileRel = rel
        else delete c.fileRel
      })
    return JSON.stringify(copy, null, 2)
  }

  /**
   * after opening: media missing at their stored path but present next to the show
   * (same relative place) are picked up from there
   */
  async function relocateMedia(showPath: string | null) {
    const media = allCues.value.filter(hasFile)
    const withRel = media.filter((c) => c.fileRel)
    const wasClean = !dirty.value
    const candidates =
      isTauri && showPath
        ? withRel.map((c) => ({ cue: c, path: resolveFrom(dirname(showPath), c.fileRel!) })).filter((x) => x.path.toLowerCase() !== x.cue.file.toLowerCase())
        : []
    let moved = 0
    if (candidates.length) {
      try {
        const missing = await checkMissing([...candidates.map((x) => x.cue.file), ...candidates.map((x) => x.path)])
        for (const x of candidates)
          if (missing.has(x.cue.file) && !missing.has(x.path)) {
            x.cue.file = x.path
            moved++
          }
      } catch {
        /* keep the stored paths */
      }
    }
    // only needed in the file: recomputed on every save
    for (const c of withRel) delete c.fileRel
    if (wasClean && !moved) {
      history.reset(contentNow())
      markSaved()
    }
    if (moved) lastInfo.value = t('media.relocated', { n: moved })
    await refreshMissingFiles()
    if (missingFiles.value.size) lastError.value = t('media.missingOnOpen', { n: missingFiles.value.size })
  }

  // ---------- loudness (EBU R128) ----------
  /** measurements still running (one file at a time) */
  const loudnessBusy = ref(new Set<string>())
  let loudnessChain: Promise<void> = Promise.resolve()
  /** results of this session by file|start|end: cues sharing a file are measured once */
  const loudnessCache = new Map<string, { lufs: number | null; peak: number | null }>()

  const canMeasure = (c: MediaCue) => isTauri && isLocalPath(c.file) && !missingFiles.value.has(c.file) && !isImageFile(c.file)

  /** measures the cues (desktop); `force` measures again even if up to date */
  function analyzeLoudness(list: MediaCue[], force = false) {
    for (const c of list) {
      const key = loudnessKey(c)
      if (!canMeasure(c) || loudnessBusy.value.has(c.id) || (!force && c.loudness?.key === key)) continue
      loudnessBusy.value.add(c.id)
      loudnessChain = loudnessChain.then(async () => {
        try {
          let r = force ? undefined : loudnessCache.get(key)
          if (!r) {
            const m = await tauriInvoke<{ lufs: number | null; peak: number | null }>('measure_loudness', { path: c.file, start: c.startAt, end: c.endAt })
            const round = (v: number | null) => (v === null ? null : Math.round(v * 10) / 10)
            r = { lufs: round(m.lufs), peak: round(m.peak) }
            loudnessCache.set(key, r)
          }
          // the cue may have changed (or gone) meanwhile
          const cur = cueById(c.id)
          if (cur && isMediaCue(cur) && loudnessKey(cur) === key) {
            cur.loudness = { ...r, key }
            if (show.value.settings.loudnessAutoNormalize) autoNormalize([cur])
          }
        } catch (e) {
          lastError.value = t('loudness.failed', { name: c.name || c.fileName, error: String((e as Error)?.message ?? e) })
        } finally {
          loudnessBusy.value.delete(c.id)
        }
      })
    }
  }

  /** sets the trim of the cues to reach the target loudness; returns what happened */
  function normalizeLoudness(list: MediaCue[]): { done: number; limited: number; missing: number } {
    const out = { done: 0, limited: 0, missing: 0 }
    if (!canEdit.value) return out
    for (const c of list) {
      const r = normalizedTrim(c, show.value.settings.loudnessTarget)
      if (!r) {
        out.missing++
        continue
      }
      c.trim = r.trim
      out.done++
      if (r.limited) out.limited++
    }
    return out
  }

  /** automatic normalization: the trim of measured cues follows the target (also in Show mode: it is not a hand edit) */
  function autoNormalize(list: MediaCue[]) {
    for (const c of list) {
      const r = normalizedTrim(c, show.value.settings.loudnessTarget)
      if (r && c.trim !== r.trim) c.trim = r.trim
    }
  }
  // turned on, or a new target: every measured cue is brought to it at once
  watch(
    () => [show.value.settings.loudnessAutoNormalize, show.value.settings.loudnessTarget] as const,
    ([on]) => {
      if (on) autoNormalize(allCues.value.filter(isMediaCue))
    },
  )

  // new files / changed trim points are measured in the background (desktop);
  // automatic normalization needs every cue measured, so it measures too
  let loudnessTimer: ReturnType<typeof setTimeout> | null = null
  watch(
    () =>
      show.value.settings.loudnessAuto || show.value.settings.loudnessAutoNormalize
        ? allCues.value
            .filter(isMediaCue)
            .map((c) => `${c.id}|${loudnessKey(c)}|${c.loudness?.key ?? ''}`)
            .join('\n')
        : '',
    (sig) => {
      if (!sig) return
      if (loudnessTimer) clearTimeout(loudnessTimer)
      loudnessTimer = setTimeout(() => analyzeLoudness(allCues.value.filter(isMediaCue)), 1500)
    },
  )

  /** points every media cue using an old path to its new path; returns how many cues changed */
  function relinkFiles(map: Map<string, string>): number {
    let n = 0
    for (const c of allCues.value)
      if (hasFile(c)) {
        const to = map.get(c.file)
        if (to && to !== c.file) {
          c.file = to
          c.fileName = basename(to)
          n++
        }
      }
    refreshMissingFiles()
    return n
  }

  function load(json: string, path: string | null) {
    let data: Show
    let savedWith = ''
    try {
      const raw = JSON.parse(json)
      savedWith = typeof raw?.savedWith === 'string' ? raw.savedWith : ''
      data = migrateShow(raw, migrateNames())
    } catch {
      throw new Error(t('show.invalidFile'))
    }
    show.value = data
    filePath.value = path
    // a show with a passcode opens locked
    if (data.settings.passcodeHash) setMode('show')
    for (const l of data.lists) fixPlayhead(l)
    selectedIds.value = activeList.value.playheadId ? [activeList.value.playheadId] : []
    resetRuntimeOverrides()
    history.reset(contentNow())
    markSaved()
    // written by a newer CueRider: what it added is not read here
    if (savedWith && compareVersions(savedWith, APP_VERSION) > 0) lastInfo.value = t('show.newerVersion', { saved: savedWith, app: APP_VERSION })
  }

  function markSaved() {
    // compared without the playheads: a GO does not make the show "modified"
    savedJson = contentNow()
    dirty.value = false
    // already safe on disk: no backup copy until it changes
    lastSnapshot = JSON.stringify(show.value)
  }

  /**
   * before the show is replaced or the app closes: offers to save unsaved changes.
   * Resolves true when it is fine to go on (saved, or the operator chose not to save).
   */
  async function confirmLeave(): Promise<boolean> {
    if (!dirty.value) return true
    const answer = await askSaveChanges(t('show.unsavedChanges', { name: show.value.name || t('show.defaultName') }), {
      save: t('show.save'),
      discard: t('show.dontSave'),
      cancel: t('common.cancel'),
    })
    if (answer === 'cancel') return false
    if (answer === 'discard') return true
    await save()
    return !dirty.value
  }

  async function newShow() {
    if (!(await confirmLeave())) return
    show.value = emptyShow({ show: t('show.defaultName'), list: t('list.defaultName'), cart: t('cart.defaultName') })
    filePath.value = null
    selectedIds.value = []
    resetRuntimeOverrides()
    history.reset(contentNow())
    markSaved()
  }

  async function save(saveAs = false) {
    try {
      const p = await saveShowFile(serializeFor, filePath.value, saveAs, show.value.name || 'show')
      if (p) {
        filePath.value = p
        markSaved()
      }
    } catch (e) {
      lastError.value = t('show.saveFailed', { error: String(e) })
    }
  }

  async function open() {
    if (!(await confirmLeave())) return
    let res: Awaited<ReturnType<typeof openShowFile>> = null
    try {
      res = await openShowFile()
    } catch (e) {
      lastError.value = t('show.openFailed', { error: String((e as Error).message ?? e) })
      return
    }
    if (res) await loadOpened(res)
  }

  /** a show at a known path (e.g. the copy made by Collect media) */
  async function openPath(path: string) {
    if (!(await confirmLeave())) return
    try {
      await loadOpened({ path, json: await readShowAt(path) })
    } catch (e) {
      lastError.value = t('show.openFailed', { error: String((e as Error).message ?? e) })
    }
  }

  async function loadOpened(res: { path: string; json: string }) {
    try {
      load(res.json, res.path)
      await relocateMedia(res.path)
    } catch (e) {
      const error = String((e as Error).message ?? e)
      // damaged show: offer the version before the last save
      const bak = res ? await readShowBackup(res.path).catch(() => null) : null
      if (res && bak && (await confirmDialog(t('show.openBackupAsk', { error, file: bak.path })))) {
        try {
          load(bak.json, res.path)
          await relocateMedia(res.path)
          // not what is on disk: modified until saved
          savedJson = null
          dirty.value = true
          return
        } catch (e2) {
          lastError.value = t('show.openFailed', { error: String((e2 as Error).message ?? e2) })
          return
        }
      }
      lastError.value = t('show.openFailed', { error })
    }
  }

  async function restoreAutosave(): Promise<boolean> {
    try {
      const raw = await readAutosave()
      if (!raw) return false
      const { path, json, dirty: wasDirty } = JSON.parse(raw)
      load(json, path)
      await relocateMedia(path)
      // unsaved work from the last session stays marked as such
      if (wasDirty) {
        savedJson = null
        dirty.value = true
        // not on disk anywhere but the autosave: the next snapshot keeps a copy
        lastSnapshot = ''
      }
      return true
    } catch {
      return false
    }
  }

  let autosaveTimer: ReturnType<typeof setTimeout> | null = null
  let dirtyTimer: ReturnType<typeof setTimeout> | null = null
  /** an already modified show edited again: back to what is saved? (once the edits settle) */
  function checkDirty() {
    dirtyTimer = null
    if (savedJson !== null && dirty.value) dirty.value = contentJson() !== savedJson
  }
  watch(
    show,
    () => {
      edits++
      if (savedJson === null) dirty.value = true
      // saved → modified shows at once (the cost of one serialization, once)
      else if (!dirty.value) dirty.value = contentNow() !== savedJson
      else {
        if (dirtyTimer) clearTimeout(dirtyTimer)
        dirtyTimer = setTimeout(checkDirty, 300)
      }
      if (!restoring) {
        if (historyTimer) clearTimeout(historyTimer)
        historyTimer = setTimeout(() => flushHistory(), 300)
      }
      if (autosaveTimer) clearTimeout(autosaveTimer)
      autosaveTimer = setTimeout(queueAutosave, 800)
    },
    { deep: true },
  )

  // ---------- autosave & snapshots ----------
  /** writes run one after the other (never two at once on the same file) */
  let autosaveChain: Promise<void> = Promise.resolve()
  /** the operator was told the autosave fails: say it once, again only after it worked */
  let autosaveFailing = false

  function queueAutosave() {
    const data = JSON.stringify({ path: filePath.value, json: showJson(), dirty: dirty.value })
    autosaveChain = autosaveChain.then(async () => {
      try {
        await writeAutosave(data)
        autosaveFailing = false
      } catch (e) {
        if (!autosaveFailing) lastError.value = t('show.autosaveFailed', { error: String((e as Error)?.message ?? e) })
        autosaveFailing = true
      }
    })
  }

  /** compact JSON of the last snapshot: a show that did not change gets no new copy */
  let lastSnapshot = ''
  async function snapshot() {
    const json = showJson()
    if (json === lastSnapshot || !show.value.lists.some((l) => l.cues.length)) return
    try {
      await writeSnapshot(show.value.name || t('show.defaultName'), JSON.stringify(show.value, null, 2))
      lastSnapshot = json
    } catch (e) {
      console.warn('snapshot failed', e)
    }
  }
  setInterval(snapshot, SNAPSHOT_INTERVAL_MS)

  watch([() => show.value.name, filePath, dirty], () => {
    const file = filePath.value ? ` — ${basename(filePath.value)}` : ''
    setWindowTitle(`${dirty.value ? '● ' : ''}${show.value.name}${file} · CueRider`)
  }, { immediate: true })

  return {
    show,
    lists,
    activeList,
    cues,
    rows,
    allCues,
    busName,
    probeChannels,
    patchName,
    inputName,
    addInput,
    removeInput,
    addPatch,
    removePatch,
    visibleBuses,
    canAddBus,
    addBus,
    removeBus,
    targetName,
    videoOutputs,
    addWebOutput,
    addWindowOutput,
    addNdiOutput,
    addObsOutput,
    virtualDeviceName,
    removeVideoOutput,
    removeWebOutput,
    isCart,
    filePath,
    dirty,
    selectedIds,
    selected,
    playheadId,
    playheadCue,
    lastError,
    lastInfo,
    relinkFiles,
    loudnessBusy,
    analyzeLoudness,
    normalizeLoudness,
    serializeFor,
    openPath,
    mode,
    canEdit,
    armOverride,
    targetOverride,
    missingFiles,
    issues,
    issueCount,
    setActiveList,
    addList,
    renameList,
    deleteList,
    moveList,
    cueById,
    listOfCue,
    isArmed,
    targetOf,
    videoTargetOf,
    autoTargetLabel,
    isNumberTaken,
    renumberCues,
    addCue,
    addMediaFiles,
    addMediaToCart,
    newCueOfType,
    setCueFile,
    addWebCues,
    removeCue,
    deleteSelected,
    duplicateSelected,
    clipboard,
    copySelected,
    cutSelected,
    paste,
    pastePropertiesToSelected,
    groupSelected,
    ungroupSelected,
    moveCues,
    moveSelectedBy,
    cueAtCell,
    moveInCart,
    resizeCart,
    select,
    reveal,
    inlineEdit,
    moveSelection,
    setPlayhead,
    movePlayhead,
    movePlayheadSequence,
    fixPlayhead,
    setMode,
    setTemplate,
    clearTemplate,
    passcodePrompt,
    hasPasscode,
    requestEdit,
    unlock,
    setPasscode,
    resetRuntimeOverrides,
    undo,
    redo,
    newShow,
    save,
    open,
    load,
    restoreAutosave,
    confirmLeave,
  }
})
