<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { CircleCheck, MonitorPlay, PanelRight, Pencil, Redo2, RotateCcw, ScrollText, TriangleAlert, Undo2 } from 'lucide-vue-next'
import { useShowStore } from './stores/show'
import { useTransportStore } from './stores/transport'
import type { Cue, CueType } from './types'
import { eventToHotkey } from './utils/format'
import { fileToPicked, isTauri, onNativeFileDrop, pathToPicked, tauriInvoke, type PickedFile } from './platform'
import { videoBridge } from './engine/videoBridge'
import { t } from './i18n'
import { startOscControl } from './engine/oscControl'
import { startMidi } from './engine/midi'
import { startWallClock } from './engine/wallClock'
import TopBar from './components/TopBar.vue'
import ListTabs from './components/ListTabs.vue'
import CueList from './components/CueList.vue'
import CartGrid from './components/CartGrid.vue'
import InspectorPanel from './components/inspector/InspectorPanel.vue'
import ActiveCues from './components/ActiveCues.vue'
import SettingsDialog from './components/SettingsDialog.vue'
import RenumberDialog from './components/dialogs/RenumberDialog.vue'
import WarningsDialog from './components/dialogs/WarningsDialog.vue'
import LoadToTimeDialog from './components/dialogs/LoadToTimeDialog.vue'
import PastePropertiesDialog from './components/dialogs/PastePropertiesDialog.vue'
import SearchPalette from './components/dialogs/SearchPalette.vue'
import RelinkDialog from './components/dialogs/RelinkDialog.vue'
import CollectDialog from './components/dialogs/CollectDialog.vue'
import AsRunDialog from './components/dialogs/AsRunDialog.vue'

const show = useShowStore()
const transport = useTransportStore()
const dialog = ref<'settings' | 'renumber' | 'warnings' | 'loadTime' | 'pasteProps' | 'search' | 'relink' | 'collect' | 'asrun' | null>(null)
const dropping = ref(false)
const inspectorOpen = ref(true)

// ---------- bottom dock: a cart next to the On air panel ----------
const carts = computed(() => show.lists.filter((l) => l.kind === 'cart'))
const dockCartId = ref<string | null>(null)
const dockCarts = computed(() => carts.value.filter((c) => c.id !== show.activeList.id))
const dockCart = computed(() => dockCarts.value.find((c) => c.id === dockCartId.value) ?? dockCarts.value[0] ?? null)

// ---------- keyboard (QLab defaults, Ctrl instead of ⌘) ----------
const NEW_CUE: Record<string, CueType> = { 'Ctrl+0': 'group', 'Ctrl+1': 'audio', 'Ctrl+3': 'video', 'Ctrl+5': 'text', 'Ctrl+7': 'fade', 'Ctrl+8': 'network' }

function cueForHotkey(hk: string): Cue | undefined {
  if (!hk) return undefined
  // the active list first, then every other list/cart (QLab hotkeys work everywhere)
  return show.allCues.find((c) => c.triggers.hotkey === hk && show.listOfCue(c.id)?.id === show.activeList.id) ?? show.allCues.find((c) => c.triggers.hotkey === hk)
}

/** returns true if the hotkey was handled */
function handleHotkey(hk: string, repeat = false): boolean {
  switch (hk) {
    case 'Space':
      if (!repeat) transport.go()
      return true
    case 'Escape':
      if (!repeat) transport.panic()
      return true
  }
  const cue = cueForHotkey(hk)
  if (cue) {
    if (!repeat) transport.triggerCue(cue)
    return true
  }
  if (NEW_CUE[hk]) {
    show.newCueOfType(NEW_CUE[hk])
    return true
  }
  switch (hk) {
    case 'BracketLeft':
      transport.pauseAll()
      return true
    case 'BracketRight':
      transport.resumeAll()
      return true
    case 'P':
      transport.togglePauseSelected()
      return true
    case 'S':
      transport.panicSelected()
      return true
    case 'V':
      transport.previewSelected()
      return true
    case 'L':
      transport.loadSelected()
      return true
    case 'ArrowUp':
      show.moveSelection(-1)
      return true
    case 'ArrowDown':
      show.moveSelection(1)
      return true
    case 'Ctrl+Shift+ArrowUp':
      show.movePlayhead(-1)
      return true
    case 'Ctrl+Shift+ArrowDown':
      show.movePlayhead(1)
      return true
    case 'Equal':
      show.movePlayheadSequence(1)
      return true
    case 'Minus':
      show.movePlayheadSequence(-1)
      return true
    case 'Alt+ArrowUp':
      show.moveSelectedBy(-1)
      return true
    case 'Alt+ArrowDown':
      show.moveSelectedBy(1)
      return true
    case 'Enter':
      if (show.selectedIds.length === 1) show.setPlayhead(show.selectedIds[0])
      return true
    case 'Delete':
      show.deleteSelected()
      return true
    case 'Ctrl+D':
      show.duplicateSelected()
      return true
    case 'Ctrl+L':
      dialog.value = 'asrun'
      return true
    case 'Ctrl+F':
      dialog.value = 'search'
      return true
    case 'F2':
      if (show.canEdit && show.selectedIds.length === 1 && !show.isCart) show.inlineEdit = { id: show.selectedIds[0], field: 'name' }
      return true
    case 'Ctrl+Shift+V':
      if (show.canEdit && show.selectedIds.length) dialog.value = 'pasteProps'
      return true
    case 'Ctrl+Z':
      show.undo()
      return true
    case 'Ctrl+Shift+Z':
    case 'Ctrl+Y':
      show.redo()
      return true
    case 'Ctrl+S':
      show.save()
      return true
    case 'Ctrl+Shift+S':
      show.save(true)
      return true
    case 'Ctrl+O':
      show.open()
      return true
    case 'Ctrl+N':
      show.newShow()
      return true
    case 'Ctrl+A':
      show.selectedIds = show.rows.map((r) => r.cue.id)
      return true
    case 'Ctrl+R':
      if (show.canEdit) dialog.value = 'renumber'
      return true
    case 'Ctrl+T':
      if (show.canEdit) dialog.value = 'loadTime'
      return true
    case 'Ctrl+I':
      inspectorOpen.value = !inspectorOpen.value
      return true
    case 'Ctrl+B':
      dialog.value = 'warnings'
      return true
    case 'Ctrl+Comma':
      dialog.value = 'settings'
      return true
    case 'Ctrl+Shift+BracketRight':
      show.setMode('show')
      return true
    case 'Ctrl+Shift+BracketLeft':
      show.setMode('edit')
      return true
  }
  return false
}

function isTyping(el: HTMLElement): boolean {
  return (
    (el.tagName === 'INPUT' && !(el as HTMLInputElement).readOnly && !['range', 'checkbox', 'radio'].includes((el as HTMLInputElement).type)) ||
    el.tagName === 'TEXTAREA' ||
    el.tagName === 'SELECT'
  )
}

function onKeydown(e: KeyboardEvent) {
  const el = e.target instanceof HTMLElement ? e.target : document.body
  if (dialog.value && e.key === 'Escape') {
    dialog.value = null
    return
  }
  if (isTyping(el)) {
    if (e.key === 'Escape') el.blur()
    if ((e.ctrlKey || e.metaKey) && e.code === 'KeyS') {
      e.preventDefault()
      el.blur()
      show.save(e.shiftKey)
    }
    return
  }
  if (el.classList.contains('hotkey')) return // HotkeyInput is capturing
  const hk = eventToHotkey(e)
  if (!hk) return
  if (handleHotkey(hk, e.repeat)) {
    e.preventDefault()
    // keep Space from "clicking" a focused button
    if (document.activeElement instanceof HTMLButtonElement) document.activeElement.blur()
  }
}

// ---------- copy / cut / paste of cues ----------
// The browser's own clipboard events (Ctrl+C/X/V, also from the Edit menu of the OS) carry
// the cues as text, so they can be pasted into another CueRider window too. While typing
// in a field, or with page text selected, the normal text clipboard is left alone.
function cueClipboardEvent(e: ClipboardEvent): boolean {
  if (dialog.value) return false
  if (e.target instanceof HTMLElement && isTyping(e.target)) return false
  const sel = window.getSelection()
  return !(sel && !sel.isCollapsed && sel.toString().trim())
}

function onCopy(e: ClipboardEvent, cut = false) {
  if (!cueClipboardEvent(e)) return
  const text = cut ? show.cutSelected() : show.copySelected()
  if (!text) return
  e.clipboardData?.setData('text/plain', text)
  e.preventDefault()
}
const onCut = (e: ClipboardEvent) => onCopy(e, true)

function onPaste(e: ClipboardEvent) {
  if (!cueClipboardEvent(e)) return
  show.paste(e.clipboardData?.getData('text/plain') ?? '')
  e.preventDefault()
}

function onKeyup(e: KeyboardEvent) {
  if (e.target instanceof HTMLElement && isTyping(e.target)) return
  const cue = cueForHotkey(eventToHotkey(e))
  if (cue?.triggers.onRelease) transport.releaseCue(cue)
}

// ---------- drag & drop of files ----------
/** files dropped at (x, y): onto a cart cell → that cart (also the docked one), else the active list */
function dropFiles(files: PickedFile[], x: number, y: number) {
  const el = (document.elementFromPoint(x, y) as HTMLElement | null)?.closest<HTMLElement>('[data-cell]')
  const list = el && show.lists.find((l) => l.id === el.dataset.list)
  if (el && list) {
    const [r, c] = el.dataset.cell!.split(',').map(Number)
    if (list.id === show.activeList.id) show.addMediaFiles(files, undefined, { r, c })
    else show.addMediaToCart(list, files, { r, c })
  } else show.addMediaFiles(files)
}

function onDragOver(e: DragEvent) {
  if (e.dataTransfer?.types.includes('Files')) {
    e.preventDefault()
    dropping.value = true
  }
}
function onDrop(e: DragEvent) {
  e.preventDefault()
  dropping.value = false
  const files = Array.from(e.dataTransfer?.files ?? [])
  if (files.length) dropFiles(files.map(fileToPicked), e.clientX, e.clientY)
}

let unlistenDrop: (() => void) | null = null
let unlistenClose: (() => void) | null = null

function onBeforeUnload(e: BeforeUnloadEvent) {
  if (show.dirty) e.preventDefault()
}

watch(
  () => show.lastInfo,
  (msg) => {
    if (msg) {
      transport.notify(msg, 'info')
      show.lastInfo = ''
    }
  },
)

watch(
  () => show.lastError,
  (err) => {
    if (err) {
      transport.notify(err)
      show.lastError = ''
    }
  },
)

onMounted(async () => {
  await show.restoreAutosave()
  startOscControl(show, transport)
  startMidi(show, transport)
  startWallClock(show, transport)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('keyup', onKeyup)
  document.addEventListener('copy', onCopy)
  document.addEventListener('cut', onCut)
  document.addEventListener('paste', onPaste)
  window.addEventListener('beforeunload', onBeforeUnload)
  videoBridge().onKey = (hk) => handleHotkey(hk)
  unlistenDrop = await onNativeFileDrop((paths, x, y) => dropFiles(paths.map(pathToPicked), x, y))
  if (isTauri) {
    // closing the app with unsaved changes: Save / Don't save / Cancel (the Rust side
    // holds the close while the guard is on and lets us decide)
    const { listen } = await import('@tauri-apps/api/event')
    let asking = false
    unlistenClose = await listen('main-close-requested', async () => {
      if (asking) return
      asking = true
      try {
        if (await show.confirmLeave()) await tauriInvoke('quit_app')
      } finally {
        asking = false
      }
    })
    await tauriInvoke('set_close_guard', { on: true })
  }
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('keyup', onKeyup)
  document.removeEventListener('copy', onCopy)
  document.removeEventListener('cut', onCut)
  document.removeEventListener('paste', onPaste)
  window.removeEventListener('beforeunload', onBeforeUnload)
  unlistenDrop?.()
  unlistenClose?.()
})
</script>

<template>
  <div class="app" @dragover="onDragOver" @dragleave.self="dropping = false" @drop="onDrop">
    <TopBar @settings="dialog = 'settings'" />
    <main class="main">
      <div class="lists">
        <ListTabs />
        <CartGrid v-if="show.isCart" :list="show.activeList" />
        <CueList v-else @renumber="dialog = 'renumber'" />
      </div>
      <InspectorPanel v-if="inspectorOpen && show.canEdit" @paste-properties="dialog = 'pasteProps'" />
    </main>
    <section class="bottom">
      <ActiveCues />
      <CartGrid v-if="dockCart" :list="dockCart" compact class="dock">
        <template #title>
          <select class="dock-select" :value="dockCart.id" @change="dockCartId = ($event.target as HTMLSelectElement).value">
            <option v-for="c in dockCarts" :key="c.id" :value="c.id">{{ c.name }}</option>
          </select>
          <button class="dock-edit" @click="show.setActiveList(dockCart.id)" :title="t('cart.openFull')"><Pencil :size="14" /></button>
        </template>
      </CartGrid>
    </section>
    <footer class="footer">
      <div class="mode">
        <button :class="{ on: show.canEdit }" @click="show.setMode('edit')" :title="t('mode.editTitle')"><Pencil :size="14" /> {{ t('mode.edit') }}</button>
        <button :class="{ on: !show.canEdit }" @click="show.setMode('show')" :title="t('mode.showTitle')"><MonitorPlay :size="14" /> {{ t('mode.show') }}</button>
      </div>
      <template v-if="show.canEdit">
        <button class="ghost" @click="show.undo()" :title="t('footer.undo') + ' (Ctrl+Z)'"><Undo2 :size="15" /></button>
        <button class="ghost" @click="show.redo()" :title="t('footer.redo') + ' (Ctrl+Shift+Z)'"><Redo2 :size="15" /></button>
        <button class="ghost" @click="inspectorOpen = !inspectorOpen" :title="t('footer.inspector') + ' (Ctrl+I)'"><PanelRight :size="15" /> {{ t('insp.title') }}</button>
      </template>
      <div class="spacer"></div>
      <button class="ghost" :class="{ bad: show.issueCount }" @click="dialog = 'warnings'" :title="t('warn.title') + ' (Ctrl+B)'">
        <template v-if="show.issueCount"><TriangleAlert :size="15" /> {{ t('footer.broken', { n: show.issueCount }) }}</template>
        <template v-else><CircleCheck :size="15" /> {{ t('footer.noBroken') }}</template>
      </button>
      <button class="ghost" @click="dialog = 'asrun'" :title="t('asrun.title') + ' (Ctrl+L)'"><ScrollText :size="15" /> {{ t('asrun.open') }}</button>
      <button class="ghost" @click="transport.resetWorkspace()" :title="t('footer.resetTitle')"><RotateCcw :size="15" /> {{ t('footer.reset') }}</button>
      <span v-if="!show.canEdit" class="badge-show">{{ t('mode.showBadge') }}</span>
    </footer>

    <SettingsDialog v-if="dialog === 'settings'" @close="dialog = null" @open="(d) => (dialog = d)" />
    <RenumberDialog v-if="dialog === 'renumber'" @close="dialog = null" />
    <WarningsDialog v-if="dialog === 'warnings'" @close="dialog = null" @relink="dialog = 'relink'" />
    <LoadToTimeDialog v-if="dialog === 'loadTime'" @close="dialog = null" />
    <PastePropertiesDialog v-if="dialog === 'pasteProps'" @close="dialog = null" />
    <SearchPalette v-if="dialog === 'search'" @close="dialog = null" />
    <RelinkDialog v-if="dialog === 'relink'" @close="dialog = null" />
    <CollectDialog v-if="dialog === 'collect'" @close="dialog = null" />
    <AsRunDialog v-if="dialog === 'asrun'" @close="dialog = null" />

    <div v-if="dropping" class="drop-hint">{{ t('app.dropHint') }}</div>

    <div class="toasts">
      <div v-for="toast in transport.toasts" :key="toast.id" class="toast" :class="toast.kind">{{ toast.text }}</div>
    </div>
  </div>
</template>

<style scoped>
.app {
  height: 100%;
  display: flex;
  flex-direction: column;
}
.main {
  flex: 1;
  display: flex;
  gap: 8px;
  padding: 8px 8px 0;
  min-height: 0;
}
.lists {
  flex: 1;
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.bottom {
  height: 250px;
  display: flex;
  gap: 8px;
  padding: 8px;
  flex-shrink: 0;
}
.dock {
  flex: 0 0 520px;
}
.dock-select {
  padding: 1px 6px;
  font-size: 12px;
  text-transform: none;
}
.dock-edit {
  margin-left: 4px;
  padding: 0 6px;
  font-size: 12px;
}
.footer {
  display: flex;
  align-items: center;
  gap: 6px;
  padding: 4px 8px;
  border-top: 1px solid var(--line);
  background: var(--bg-2);
  font-size: 12px;
}
.footer .mode {
  display: flex;
}
.footer .mode button {
  border-radius: 0;
  padding: 3px 10px;
  font-size: 12px;
}
.footer .mode button:first-child {
  border-radius: 6px 0 0 6px;
}
.footer .mode button:last-child {
  border-radius: 0 6px 6px 0;
}
.footer .mode button.on {
  background: var(--accent);
  border-color: var(--accent);
}
.ghost {
  background: none;
  border-color: transparent;
  padding: 3px 8px;
  font-size: 12px;
  color: var(--text-2);
}
.ghost.bad {
  color: var(--stop);
}
.badge-show {
  background: var(--go-dark);
  color: #fff;
  font-weight: 700;
  letter-spacing: 0.08em;
  padding: 2px 8px;
  border-radius: 4px;
  font-size: 11px;
}
.drop-hint {
  position: fixed;
  inset: 0;
  display: grid;
  place-items: center;
  font-size: 22px;
  font-weight: 600;
  background: rgba(0, 144, 255, 0.15);
  border: 3px dashed var(--accent);
  pointer-events: none;
  z-index: 60;
}
.toasts {
  position: fixed;
  right: 14px;
  bottom: 40px;
  display: flex;
  flex-direction: column;
  gap: 6px;
  z-index: 70;
  max-width: 420px;
}
.toast {
  padding: 8px 12px;
  border-radius: 6px;
  background: var(--bg-4);
  border: 1px solid var(--line);
  box-shadow: 0 4px 20px rgba(0, 0, 0, 0.4);
}
.toast.error {
  background: #3a1d20;
  border-color: #6b2a2e;
}
</style>
