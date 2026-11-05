import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'
import type { AudioCue, CartSlot, Cue, CueType, Show, ShowSettings, VideoCue } from '../types'
import { isMediaCue } from '../types'
import { baseName, isVideoFile, uid } from '../utils/format'
import { confirmDialog, mediaUrl, openShowFile, saveShowFile, setWindowTitle, type PickedFile } from '../platform'
import { probeDuration } from '../engine/audioEngine'
import { t, type MessageKey } from '../i18n'

const AUTOSAVE_KEY = 'cuerider.autosave'

export const CUE_COLORS = ['', '#e5484d', '#f76b15', '#ffc53d', '#46a758', '#12a594', '#0090ff', '#8e4ec6', '#d6409f']

export function cueTypeLabel(type: CueType): string {
  return t(`cueType.${type}` as MessageKey)
}

function defaultSettings(): ShowSettings {
  return {
    buses: { queue: { deviceId: '', volume: 0 }, cart: { deviceId: '', volume: 0 } },
    transition: 'crossfade',
    transitionTime: 2,
    autoRemovePlayed: false,
    panicFade: 1.5,
    goLockMs: 250,
    cartColumns: 4,
  }
}

const MEDIA_DEFAULTS = { pan: 0, transition: 'default' as const, transitionTime: 0 }

/** brings shows saved by older versions up to date */
function migrate(data: Show) {
  const old = data.settings as Partial<ShowSettings> & { masterVolume?: number; outputDeviceId?: string }
  const def = defaultSettings()
  const settings: ShowSettings = { ...def, ...old, buses: { ...def.buses, ...(old.buses ?? {}) } }
  if (!old.buses) settings.buses.queue = { deviceId: old.outputDeviceId ?? '', volume: old.masterVolume ?? 0 }
  delete (settings as { masterVolume?: number }).masterVolume
  delete (settings as { outputDeviceId?: string }).outputDeviceId
  data.settings = settings
  for (const c of data.cues) {
    if (isMediaCue(c)) Object.assign(c, { ...MEDIA_DEFAULTS, ...c })
    if (c.type === 'video' && !c.target) c.target = 'window'
  }
}

export function emptyCart(n = 16): CartSlot[] {
  return Array.from({ length: n }, (_, i) => ({
    id: uid(),
    label: '',
    color: '',
    file: '',
    fileName: '',
    volume: 0,
    fadeIn: 0,
    fadeOut: 0.2,
    loop: false,
    fileDuration: 0,
    hotkey: i < 12 ? `F${i + 1}` : '',
    mode: 'toggle',
  }))
}

function emptyShow(): Show {
  return { app: 'CueRider', version: 1, name: t('show.defaultName'), cues: [], cart: emptyCart(), settings: defaultSettings() }
}

export function createCue(type: CueType, number: string): Cue {
  const base = { id: uid(), number, name: '', color: '', preWait: 0, continueMode: 'none' as const, hotkey: '', notes: '', disabled: false }
  const media = { file: '', fileName: '', volume: 0, startAt: 0, endAt: 0, fadeIn: 0, fadeOut: 0, loop: false, fileDuration: 0, ...MEDIA_DEFAULTS }
  switch (type) {
    case 'audio':
      return { ...base, ...media, type, name: t('cueType.audio') }
    case 'video':
      return { ...base, ...media, type, name: t('cueType.video'), fit: 'contain', holdLastFrame: false, target: 'window' }
    case 'fade':
      return { ...base, type, name: t('cueType.fade'), targetId: '', duration: 3, targetVolume: -60, stopWhenDone: true }
    case 'stop':
      return { ...base, type, name: t('cue.stopAllName'), targetId: '', fadeTime: 1 }
    case 'wait':
      return { ...base, type, name: t('cue.waitName'), duration: 5 }
    case 'memo':
      return { ...base, type, name: t('cue.memoName') }
  }
}

export const useShowStore = defineStore('show', () => {
  const show = ref<Show>(emptyShow())
  const filePath = ref<string | null>(null)
  const dirty = ref(false)
  const selectedIds = ref<string[]>([])
  const playheadId = ref<string | null>(null)
  const lastError = ref<string>('')

  const cues = computed(() => show.value.cues)
  const selected = computed<Cue | null>(() => (selectedIds.value.length === 1 ? (cues.value.find((c) => c.id === selectedIds.value[0]) ?? null) : null))
  const playheadIndex = computed(() => cues.value.findIndex((c) => c.id === playheadId.value))
  const playheadCue = computed(() => cues.value[playheadIndex.value] ?? null)

  function cueById(id: string) {
    return cues.value.find((c) => c.id === id)
  }

  function nextNumber(afterIndex: number): string {
    const nums = cues.value.map((c) => parseFloat(c.number)).filter((n) => !isNaN(n))
    const prev = parseFloat(cues.value[afterIndex]?.number ?? '')
    const next = parseFloat(cues.value[afterIndex + 1]?.number ?? '')
    if (!isNaN(prev) && !isNaN(next)) {
      const cand = Math.floor(prev) + 1
      if (cand < next) return String(cand)
      const mid = Math.round(((prev + next) / 2) * 10) / 10
      if (mid > prev && mid < next) return String(mid)
      return ''
    }
    if (!isNaN(prev)) return String(Math.floor(prev) + 1)
    return String((nums.length ? Math.floor(Math.max(...nums)) : 0) + 1)
  }

  function insertIndex(): number {
    const idxs = selectedIds.value.map((id) => cues.value.findIndex((c) => c.id === id)).filter((i) => i >= 0)
    return idxs.length ? Math.max(...idxs) : cues.value.length - 1
  }

  function addCue(type: CueType, at = insertIndex()): Cue {
    const cue = createCue(type, nextNumber(at))
    // sensible default targets for control cues
    if (type === 'fade') {
      const prevMedia = [...cues.value.slice(0, at + 1)].reverse().find(isMediaCue)
      if (prevMedia) {
        cue.name = t('cue.fadeOutName', { name: prevMedia.name })
        ;(cue as { targetId: string }).targetId = prevMedia.id
      }
    }
    cues.value.splice(at + 1, 0, cue)
    selectedIds.value = [cue.id]
    if (!playheadId.value) playheadId.value = cue.id
    return cue
  }

  async function addMediaFiles(files: PickedFile[], forceType?: 'audio' | 'video') {
    let at = insertIndex()
    const added: Cue[] = []
    for (const f of files) {
      const type = forceType ?? (isVideoFile(f.name) ? 'video' : 'audio')
      const cue = createCue(type, nextNumber(at)) as AudioCue | VideoCue
      cue.file = f.file
      cue.fileName = f.name
      cue.name = baseName(f.name)
      cues.value.splice(at + 1, 0, cue)
      at++
      added.push(cue)
      probeDuration(mediaUrl(f.file), type === 'video').then((d) => {
        const c = cueById(cue.id)
        if (c && isMediaCue(c)) c.fileDuration = d
      })
    }
    if (added.length) {
      selectedIds.value = added.map((c) => c.id)
      if (!playheadId.value) playheadId.value = added[0].id
    }
  }

  async function setCueFile(cue: AudioCue | VideoCue, f: PickedFile) {
    cue.file = f.file
    cue.fileName = f.name
    if (!cue.name || [t('cueType.audio'), t('cueType.video'), 'Audio', 'Video'].includes(cue.name)) cue.name = baseName(f.name)
    cue.fileDuration = await probeDuration(mediaUrl(f.file), cue.type === 'video')
  }

  async function setCartFile(slot: CartSlot, f: PickedFile) {
    slot.file = f.file
    slot.fileName = f.name
    if (!slot.label) slot.label = baseName(f.name)
    slot.fileDuration = await probeDuration(mediaUrl(f.file))
  }

  /** remove one cue (used by "auto-remove played"); keeps playhead/selection sane */
  function removeCue(id: string) {
    const idx = cues.value.findIndex((c) => c.id === id)
    if (idx < 0) return
    cues.value.splice(idx, 1)
    for (const c of cues.value) {
      if ((c.type === 'fade' || c.type === 'stop') && c.targetId === id) c.targetId = ''
    }
    selectedIds.value = selectedIds.value.filter((x) => x !== id)
    if (playheadId.value === id) playheadId.value = cues.value[idx]?.id ?? null
  }

  function deleteSelected() {
    if (!selectedIds.value.length) return
    const firstIdx = Math.min(...selectedIds.value.map((id) => cues.value.findIndex((c) => c.id === id)).filter((i) => i >= 0))
    const removed = new Set(selectedIds.value)
    show.value.cues = cues.value.filter((c) => !removed.has(c.id))
    // clear dangling targets
    for (const c of show.value.cues) {
      if ((c.type === 'fade' || c.type === 'stop') && removed.has(c.targetId)) c.targetId = ''
    }
    const next = show.value.cues[Math.min(firstIdx, show.value.cues.length - 1)]
    selectedIds.value = next ? [next.id] : []
    if (playheadId.value && removed.has(playheadId.value)) playheadId.value = next?.id ?? null
  }

  function duplicateSelected() {
    const idxs = selectedIds.value.map((id) => cues.value.findIndex((c) => c.id === id)).filter((i) => i >= 0).sort((a, b) => a - b)
    if (!idxs.length) return
    let at = idxs[idxs.length - 1]
    const copies: Cue[] = []
    for (const i of idxs) {
      const copy = { ...JSON.parse(JSON.stringify(cues.value[i])), id: uid(), number: nextNumber(at), hotkey: '' } as Cue
      cues.value.splice(at + 1, 0, copy)
      at++
      copies.push(copy)
    }
    selectedIds.value = copies.map((c) => c.id)
  }

  function moveCues(ids: string[], toIndex: number) {
    const moving = cues.value.filter((c) => ids.includes(c.id))
    const before = cues.value.slice(0, toIndex).filter((c) => !ids.includes(c.id))
    const after = cues.value.slice(toIndex).filter((c) => !ids.includes(c.id))
    show.value.cues = [...before, ...moving, ...after]
  }

  function moveSelectedBy(delta: number) {
    const idxs = selectedIds.value.map((id) => cues.value.findIndex((c) => c.id === id)).sort((a, b) => a - b)
    if (!idxs.length) return
    const target = delta < 0 ? Math.max(0, idxs[0] + delta) : Math.min(cues.value.length, idxs[idxs.length - 1] + 1 + delta)
    moveCues([...selectedIds.value], target)
  }

  function renumberAll() {
    let n = 1
    for (const c of cues.value) if (c.type !== 'memo') c.number = String(n++)
  }

  function select(id: string, mode: 'single' | 'toggle' | 'range' = 'single') {
    if (mode === 'toggle') {
      selectedIds.value = selectedIds.value.includes(id) ? selectedIds.value.filter((x) => x !== id) : [...selectedIds.value, id]
    } else if (mode === 'range' && selectedIds.value.length) {
      const a = cues.value.findIndex((c) => c.id === selectedIds.value[selectedIds.value.length - 1])
      const b = cues.value.findIndex((c) => c.id === id)
      const [lo, hi] = a < b ? [a, b] : [b, a]
      selectedIds.value = cues.value.slice(lo, hi + 1).map((c) => c.id)
    } else selectedIds.value = [id]
  }

  function setPlayhead(id: string | null) {
    playheadId.value = id
  }

  function movePlayhead(delta: number) {
    if (!cues.value.length) return
    const i = playheadIndex.value < 0 ? 0 : Math.max(0, Math.min(cues.value.length - 1, playheadIndex.value + delta))
    playheadId.value = cues.value[i].id
    selectedIds.value = [cues.value[i].id]
  }

  // ---------- file ops ----------
  function serialize(): string {
    return JSON.stringify(show.value, null, 2)
  }

  function load(json: string, path: string | null) {
    const data = JSON.parse(json) as Show
    if (data.app !== 'CueRider' || !Array.isArray(data.cues)) throw new Error(t('show.invalidFile'))
    migrate(data)
    if (!Array.isArray(data.cart) || !data.cart.length) data.cart = emptyCart()
    show.value = data
    filePath.value = path
    selectedIds.value = data.cues[0] ? [data.cues[0].id] : []
    playheadId.value = data.cues.find((c) => !c.disabled)?.id ?? null
    queueMicrotask(() => (dirty.value = false))
  }

  async function confirmDiscard(): Promise<boolean> {
    return !dirty.value || confirmDialog(t('show.confirmDiscard'))
  }

  async function newShow() {
    if (!(await confirmDiscard())) return
    show.value = emptyShow()
    filePath.value = null
    selectedIds.value = []
    playheadId.value = null
    queueMicrotask(() => (dirty.value = false))
  }

  async function save(saveAs = false) {
    try {
      const p = await saveShowFile(serialize(), filePath.value, saveAs, show.value.name || 'show')
      if (p) {
        filePath.value = p
        dirty.value = false
      }
    } catch (e) {
      lastError.value = t('show.saveFailed', { error: String(e) })
    }
  }

  async function open() {
    if (!(await confirmDiscard())) return
    try {
      const res = await openShowFile()
      if (res) load(res.json, res.path)
    } catch (e) {
      lastError.value = t('show.openFailed', { error: String(e) })
    }
  }

  function restoreAutosave(): boolean {
    try {
      const raw = localStorage.getItem(AUTOSAVE_KEY)
      if (!raw) return false
      const { path, json } = JSON.parse(raw)
      load(json, path)
      return true
    } catch {
      return false
    }
  }

  let autosaveTimer: ReturnType<typeof setTimeout> | null = null
  watch(
    show,
    () => {
      dirty.value = true
      if (autosaveTimer) clearTimeout(autosaveTimer)
      autosaveTimer = setTimeout(() => {
        try {
          localStorage.setItem(AUTOSAVE_KEY, JSON.stringify({ path: filePath.value, json: serialize() }))
        } catch {
          /* quota */
        }
      }, 800)
    },
    { deep: true },
  )

  watch([() => show.value.name, filePath, dirty], () => {
    const file = filePath.value ? ` — ${filePath.value.split(/[\\/]/).pop()}` : ''
    setWindowTitle(`${dirty.value ? '● ' : ''}${show.value.name}${file} · CueRider`)
  })

  return {
    show,
    cues,
    filePath,
    dirty,
    selectedIds,
    selected,
    playheadId,
    playheadIndex,
    playheadCue,
    lastError,
    cueById,
    addCue,
    addMediaFiles,
    setCueFile,
    setCartFile,
    deleteSelected,
    removeCue,
    duplicateSelected,
    moveCues,
    moveSelectedBy,
    renumberAll,
    select,
    setPlayhead,
    movePlayhead,
    newShow,
    save,
    open,
    load,
    restoreAutosave,
  }
})
