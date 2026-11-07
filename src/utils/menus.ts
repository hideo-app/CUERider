/**
 * The right-click menus of each area, built from the actions the toolbars, buttons and
 * shortcuts already use (see openContextMenu). Shortcuts are shown as on this keyboard.
 */
import { ref } from 'vue'
import {
  ArrowLeft,
  ArrowRight,
  ClipboardPaste,
  Copy,
  CopyPlus,
  Crosshair,
  FileAudio,
  FolderOpen,
  Group,
  Link,
  ListOrdered,
  LocateFixed,
  Pause,
  Pencil,
  Play,
  Plus,
  Scissors,
  SkipBack,
  Square,
  Timer,
  Trash2,
  TrendingDown,
  Ungroup,
} from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../stores/show'
import { useTransportStore, type RunningCue } from '../stores/transport'
import { isMediaCue, type Cue, type CueList, type CueType } from '../types'
import { pickMediaFiles } from '../platform'
import { webMedia } from '../engine/webMedia'
import { hotkeyLabel } from './keyLabels'
import { t } from '../i18n'
import type { MenuEntry } from './contextMenu'

/** dialogs App.vue owns, asked for from a menu */
export type AppDialog = 'renumber' | 'loadTime' | 'pasteProps'
export const dialogRequest = ref<AppDialog | null>(null)

const k = hotkeyLabel

async function toClipboard(text: string | null) {
  if (text) await navigator.clipboard.writeText(text).catch(() => {})
}

/** the cue rows of a list (right-click on a row: it is selected first by CueRow) */
export function cueRowMenu(cue: Cue): MenuEntry[] {
  const show = useShowStore()
  const transport = useTransportStore()
  const sel = show.selectedIds.map((id) => show.cueById(id)).filter((c): c is Cue => !!c)
  const one = sel.length === 1 ? sel[0] : null
  const edit = show.canEdit
  const running = sel.some((c) => transport.runningByRef.has(c.id))
  const paused = sel.some((c) => transport.runningByRef.get(c.id)?.state === 'paused')
  const allArmed = sel.every((c) => show.isArmed(c))
  const hasGroup = sel.some((c) => c.type === 'group')
  return [
    { section: one ? `${one.number ? one.number + ' · ' : ''}${one.name || cueTypeLabel(one.type)}` : t('ctx.selected', { n: sel.length }) },
    one && { label: t('ctx.goFrom'), icon: Play, action: () => transport.goFrom(cue.id) },
    { label: t('ctx.preview'), icon: FileAudio, shortcut: k('V'), action: () => transport.previewSelected() },
    one && { label: t('ctx.playhead'), icon: Crosshair, shortcut: k('Enter'), action: () => show.setPlayhead(cue.id) },
    { label: t('ctx.load'), icon: LocateFixed, shortcut: k('L'), action: () => transport.loadSelected() },
    one && isMediaCue(one) && { label: t('ctx.loadTime'), icon: Timer, shortcut: k('Ctrl+T'), action: () => (dialogRequest.value = 'loadTime') },
    running && { label: paused ? t('top.resume') : t('top.pause'), icon: paused ? Play : Pause, shortcut: k('P'), action: () => transport.togglePauseSelected() },
    running && { label: t('ctx.stop'), icon: Square, shortcut: k('S'), action: () => transport.panicSelected() },
    edit && 'sep',
    edit && one && { label: t('ctx.rename'), icon: Pencil, shortcut: 'F2', action: () => (show.inlineEdit = { id: one.id, field: 'name' }) },
    edit && {
      label: t('ctx.armed'),
      checked: allArmed,
      action: () => sel.forEach((c) => (c.armed = !allArmed)),
    },
    edit && 'sep',
    edit && { label: t('clip.cut'), icon: Scissors, shortcut: k('Ctrl+X'), action: () => void toClipboard(show.cutSelected()) },
    edit && { label: t('clip.copy'), icon: Copy, shortcut: k('Ctrl+C'), action: () => void toClipboard(show.copySelected()) },
    edit && { label: t('clip.paste'), icon: ClipboardPaste, shortcut: k('Ctrl+V'), disabled: !show.clipboard.length, action: () => show.paste() },
    edit && { label: t('ctx.pasteProps'), shortcut: k('Ctrl+Shift+V'), disabled: !show.clipboard.length, action: () => (dialogRequest.value = 'pasteProps') },
    edit && { label: t('list.duplicate'), icon: CopyPlus, shortcut: k('Ctrl+D'), action: () => show.duplicateSelected() },
    edit && one && { label: t('tpl.make', { type: cueTypeLabel(one.type) }), action: () => show.setTemplate(one) },
    edit && one && !!show.show.settings.templates?.[one.type] && { label: t('tpl.clear', { type: cueTypeLabel(one.type) }), action: () => show.clearTemplate(one.type) },
    edit && 'sep',
    edit && { label: t('ctx.group'), icon: Group, shortcut: k('Ctrl+0'), action: () => void show.newCueOfType('group') },
    edit && hasGroup && { label: t('list.ungroup'), icon: Ungroup, action: () => show.ungroupSelected() },
    edit && { label: t('ctx.renumber'), icon: ListOrdered, shortcut: k('Ctrl+R'), action: () => (dialogRequest.value = 'renumber') },
    edit && 'sep',
    edit && { label: t('ctx.delete'), icon: Trash2, shortcut: t('ctx.keyDelete'), danger: true, action: () => show.deleteSelected() },
  ]
}

const NEW_TYPES: { type: CueType; key?: string }[] = [
  { type: 'audio', key: 'Ctrl+1' },
  { type: 'video', key: 'Ctrl+3' },
  { type: 'text', key: 'Ctrl+5' },
  { type: 'group', key: 'Ctrl+0' },
  { type: 'fade', key: 'Ctrl+7' },
  { type: 'wait' },
  { type: 'memo' },
  { type: 'network', key: 'Ctrl+8' },
]

/** the empty part of a cue list */
export function listMenu(): MenuEntry[] {
  const show = useShowStore()
  if (!show.canEdit) return []
  return [
    { label: t('clip.paste'), icon: ClipboardPaste, shortcut: k('Ctrl+V'), disabled: !show.clipboard.length, action: () => show.paste() },
    'sep',
    { section: t('ctx.newCue') },
    ...NEW_TYPES.map((n) => ({ label: cueTypeLabel(n.type), icon: Plus, shortcut: n.key ? k(n.key) : undefined, action: () => void show.newCueOfType(n.type) })),
    { label: t('web.fromLink'), icon: Link, action: () => (webMedia.dialog = { text: '' }) },
    'sep',
    { label: t('ctx.renumber'), icon: ListOrdered, shortcut: k('Ctrl+R'), disabled: !show.cues.length, action: () => (dialogRequest.value = 'renumber') },
  ]
}

/** a cart slot: its cue (selected first), or an empty slot */
export function cartMenu(list: CueList, cell: { r: number; c: number; cue?: Cue | null }): MenuEntry[] {
  const show = useShowStore()
  const transport = useTransportStore()
  const edit = show.canEdit
  const cue = cell.cue
  if (!cue) {
    if (!edit) return []
    return [
      {
        label: t('ctx.addFile'),
        icon: FolderOpen,
        action: async () => {
          const files = await pickMediaFiles('any', false)
          if (!files.length) return
          const added = show.addMediaToCart(list, files, { r: cell.r, c: cell.c })
          show.selectedIds = added.map((c) => c.id)
        },
      },
      // web links from this slot on
      { label: t('web.fromLink'), icon: Link, action: () => (webMedia.dialog = { text: '', cart: { listId: list.id, at: { r: cell.r, c: cell.c } } }) },
      { label: t('clip.paste'), icon: ClipboardPaste, shortcut: k('Ctrl+V'), disabled: !show.clipboard.length, action: () => show.paste() },
    ]
  }
  const run = transport.runningByRef.get(cue.id)
  return [
    { section: cue.name || cueTypeLabel(cue.type) },
    run
      ? { label: t('ctx.stop'), icon: Square, action: () => transport.stopRef(cue.id, show.show.settings.panicFade) }
      : { label: t('ctx.play'), icon: Play, action: () => transport.triggerCue(cue) },
    run && { label: run.state === 'paused' ? t('top.resume') : t('top.pause'), icon: run.state === 'paused' ? Play : Pause, action: () => transport.togglePauseInstance(run.iid) },
    { label: t('ctx.preview'), icon: FileAudio, action: () => transport.preview(cue) },
    edit && 'sep',
    edit &&
      isMediaCue(cue) && {
        label: t('ctx.changeFile'),
        icon: FolderOpen,
        action: async () => {
          const files = await pickMediaFiles(cue.type === 'video' ? 'video' : 'audio', false)
          if (files[0]) await show.setCueFile(cue, files[0])
        },
      },
    edit && { label: t('ctx.armed'), checked: show.isArmed(cue), action: () => (cue.armed = !show.isArmed(cue)) },
    edit && 'sep',
    edit && { label: t('clip.cut'), icon: Scissors, shortcut: k('Ctrl+X'), action: () => void toClipboard(show.cutSelected()) },
    edit && { label: t('clip.copy'), icon: Copy, shortcut: k('Ctrl+C'), action: () => void toClipboard(show.copySelected()) },
    edit && { label: t('list.duplicate'), icon: CopyPlus, shortcut: k('Ctrl+D'), action: () => show.duplicateSelected() },
    edit && 'sep',
    edit && { label: t('ctx.delete'), icon: Trash2, shortcut: t('ctx.keyDelete'), danger: true, action: () => show.deleteSelected() },
  ]
}

/** a running cue in the On air panel */
export function onAirMenu(r: RunningCue): MenuEntry[] {
  const show = useShowStore()
  const transport = useTransportStore()
  const seek = r.seekable && r.state !== 'prewait'
  return [
    { section: r.name },
    { label: r.state === 'paused' ? t('top.resume') : t('top.pause'), icon: r.state === 'paused' ? Play : Pause, action: () => transport.togglePauseInstance(r.iid) },
    seek && { label: t('active.restart'), icon: SkipBack, action: () => transport.seekInstance(r.iid, 0) },
    seek && { label: t('active.back10'), action: () => transport.nudgeInstance(r.iid, -10) },
    seek && { label: t('active.fwd10'), action: () => transport.nudgeInstance(r.iid, 10) },
    'sep',
    { label: t('ctx.fadeOut'), icon: TrendingDown, action: () => transport.stopInstance(r.iid, show.show.settings.panicFade) },
    { label: t('active.stopNow'), icon: Square, danger: true, action: () => transport.stopInstance(r.iid, 0) },
    'sep',
    show.cueById(r.cueId) && { label: t('ctx.reveal'), icon: LocateFixed, action: () => show.reveal(r.cueId) },
  ]
}

/** a list / cart tab */
export function tabMenu(list: CueList, index: number, rename: () => void): MenuEntry[] {
  const show = useShowStore()
  if (!show.canEdit) return []
  const n = show.lists.length
  return [
    { section: list.name },
    { label: t('ctx.rename'), icon: Pencil, action: rename },
    index > 0 && { label: t('ctx.moveLeft'), icon: ArrowLeft, shortcut: 'Alt+←', action: () => show.moveList(list.id, index - 1) },
    index < n - 1 && { label: t('ctx.moveRight'), icon: ArrowRight, shortcut: 'Alt+→', action: () => show.moveList(list.id, index + 2) },
    'sep',
    { label: t('tabs.addList'), icon: Plus, action: () => show.addList('list') },
    { label: t('tabs.addCart'), icon: Plus, action: () => show.addList('cart') },
    n > 1 && 'sep',
    n > 1 && { label: t('tabs.delete'), icon: Trash2, danger: true, action: () => void show.deleteList(list.id) },
  ]
}
