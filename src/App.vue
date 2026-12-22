<script setup lang="ts">
import { keyLabel } from './utils/keyLabels'
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Activity, CircleAlert, CircleCheck, Info, Logs, MonitorSpeaker, MonitorPlay, PanelRight, Pencil, Redo2, RotateCcw, ScrollText, TriangleAlert, Undo2 } from 'lucide-vue-next'
import { useShowStore } from './stores/show'
import { useTransportStore } from './stores/transport'
import { NEW_CUE_KEYS, type Cue, type CueType } from './types'
import { eventToHotkey } from './utils/format'
import { confirmDialog, fileToPicked, isTauri, onNativeFileDrop, pathToPicked, tauriInvoke, type PickedFile } from './platform'
import { videoBridge } from './engine/videoBridge'
import { APP_VERSION } from './version'
import { appLog, catchUncaught } from './engine/appLog'
import LogDialog from './components/dialogs/LogDialog.vue'
import BusPreview from './components/BusPreview.vue'
import { t } from './i18n'
import { startOscControl } from './engine/oscControl'
import { startRemoteControl } from './engine/remoteControl'
import { startMidi } from './engine/midi'
import { startWallClock } from './engine/wallClock'
import { startTimecode } from './engine/timecodeIn'
import TopBar from './components/TopBar.vue'
import ListTabs from './components/ListTabs.vue'
import CueList from './components/CueList.vue'
import CartGrid from './components/CartGrid.vue'
import InspectorPanel from './components/inspector/InspectorPanel.vue'
import ActiveCues from './components/ActiveCues.vue'
const SettingsDialog = defineAsyncComponent(() => import('./components/SettingsDialog.vue'))
import RenumberDialog from './components/dialogs/RenumberDialog.vue'
import WarningsDialog from './components/dialogs/WarningsDialog.vue'
import LoadToTimeDialog from './components/dialogs/LoadToTimeDialog.vue'
import PasscodeDialog from './components/dialogs/PasscodeDialog.vue'
import PastePropertiesDialog from './components/dialogs/PastePropertiesDialog.vue'
import SearchPalette from './components/dialogs/SearchPalette.vue'
// rarely used dialogs: loaded the first time they open, not with the main window
const RelinkDialog = defineAsyncComponent(() => import('./components/dialogs/RelinkDialog.vue'))
const CollectDialog = defineAsyncComponent(() => import('./components/dialogs/CollectDialog.vue'))
const AsRunDialog = defineAsyncComponent(() => import('./components/dialogs/AsRunDialog.vue'))
const WebImportDialog = defineAsyncComponent(() => import('./components/dialogs/WebImportDialog.vue'))
import { isOnlyUrls, startWebMedia, webMedia } from './engine/webMedia'
import ContextMenu from './components/ContextMenu.vue'
const PerfPanel = defineAsyncComponent(() => import('./components/PerfPanel.vue'))
import { dialogRequest } from './utils/menus'

const show = useShowStore()
const transport = useTransportStore()
/** the Performance panel (floating, not modal) */
const perfOpen = ref(false)
const busPreviewOpen = ref(false)
const dialog = ref<'settings' | 'renumber' | 'warnings' | 'log' | 'loadTime' | 'pasteProps' | 'search' | 'relink' | 'collect' | 'asrun' | null>(null)
// a right-click menu asks for one of these
watch(dialogRequest, (d) => {
  if (!d) return
  dialog.value = d
  dialogRequest.value = null
})
const dropping = ref(false)
/** where Settings opens (the link import asks for its own part) */
const settingsAt = ref<'web' | undefined>()
const inspectorOpen = ref(true)

// ---------- narrow window (e.g. a third of the screen): everything in one column ----------
/** same breakpoint as the CSS below and TopBar.vue */
const NARROW = '(max-width: 820px)'
const narrowQuery = window.matchMedia(NARROW)
const narrow = ref(narrowQuery.matches)
/** the inspector closes by itself when the window gets narrow (the list needs the height) and comes back when it widens */
let inspectorBeforeNarrow = true
function onNarrowChange() {
  narrow.value = narrowQuery.matches
}
watch(
  narrow,
  (n) => {
    if (n) {
      inspectorBeforeNarrow = inspectorOpen.value
      inspectorOpen.value = false
    } else inspectorOpen.value = inspectorBeforeNarrow
  },
  { immediate: true },
)

// ---------- bottom dock: a cart next to the On air panel ----------
const carts = computed(() => show.lists.filter((l) => l.kind === 'cart'))
const dockCartId = ref<string | null>(null)
const dockCarts = computed(() => carts.value.filter((c) => c.id !== show.activeList.id))
const dockCart = computed(() => dockCarts.value.find((c) => c.id === dockCartId.value) ?? dockCarts.value[0] ?? null)

// ---------- keyboard (QLab defaults, Ctrl instead of ⌘) ----------
const NEW_CUE: Record<string, CueType> = Object.fromEntries(Object.entries(NEW_CUE_KEYS).map(([type, key]) => [`Ctrl+${key}`, type as CueType]))

function cueForHotkey(hk: string): Cue | undefined {
  if (!hk) return undefined
  // the active list first, then every other list/cart (QLab hotkeys work everywhere)
  return show.allCues.find((c) => c.triggers.hotkey === hk && show.listOfCue(c.id)?.id === show.activeList.id) ?? show.allCues.find((c) => c.triggers.hotkey === hk)
}

/** cues started by a key still down, by physical key (the modifiers may be released first) */
const heldKeys = new Map<string, Cue>()

/** returns true if the hotkey was handled; `code`: the key, when its release will be seen here too */
function handleHotkey(hk: string, repeat = false, code = ''): boolean {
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
    if (!repeat) {
      if (code) {
        heldKeys.set(code, cue)
        transport.pressCue(cue)
      } else transport.tapCue(cue)
    }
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
    // keyboard alternative to dragging the list tabs
    case 'Alt+ArrowLeft':
    case 'Alt+ArrowRight': {
      const i = show.lists.findIndex((l) => l.id === show.activeList.id)
      show.moveList(show.activeList.id, hk === 'Alt+ArrowLeft' ? i - 1 : i + 2)
      return true
    }
    case 'Ctrl+L':
      dialog.value = 'asrun'
      return true
    case 'Ctrl+Shift+P':
      perfOpen.value = !perfOpen.value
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
    // never replace the show while cues are playing (they would keep going with no list)
    case 'Ctrl+O':
      if (!transport.running.length) show.open()
      else show.lastInfo = t('top.stopFirst')
      return true
    case 'Ctrl+N':
      if (!transport.running.length) show.newShow()
      else show.lastInfo = t('top.stopFirst')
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
      show.requestEdit()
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
    if (e.key === 'Escape') {
      el.blur()
      // a closed <select> has no use for Esc: it stays the panic key
      if (el.tagName === 'SELECT') {
        e.preventDefault()
        if (!e.repeat) transport.panic()
      }
    }
    if ((e.ctrlKey || e.metaKey) && e.code === 'KeyS') {
      e.preventDefault()
      el.blur()
      show.save(e.shiftKey)
    }
    return
  }
  if (dialog.value) return // keys pressed while a dialog is open stay in the dialog (no GO / hotkeys on the hidden list)
  if (el.classList.contains('hotkey')) return // HotkeyInput is capturing
  const hk = eventToHotkey(e)
  if (!hk) return
  if (handleHotkey(hk, e.repeat, e.code)) {
    e.preventDefault()
    // keep Space from "clicking" a focused button
    if (document.activeElement instanceof HTMLButtonElement) document.activeElement.blur()
  }
}

/** footer Reset: a hard stop of everything, so ask first when something is playing */
async function resetWorkspace() {
  if (transport.running.length && !(await confirmDialog(t('footer.resetConfirm', { n: transport.running.length })))) return
  transport.resetWorkspace()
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
  const text = e.clipboardData?.getData('text/plain') ?? ''
  // links of web pages (YouTube, Instagram, TikTok…): offered for import as cues
  if (show.canEdit && isOnlyUrls(text)) webMedia.dialog = { text }
  else show.paste(text)
  e.preventDefault()
}

function onKeyup(e: KeyboardEvent) {
  const held = heldKeys.get(e.code)
  heldKeys.delete(e.code)
  if (!held && e.target instanceof HTMLElement && isTyping(e.target)) return
  const cue = held ?? cueForHotkey(eventToHotkey(e))
  if (cue) transport.releaseCue(cue)
}
/** the window lost the focus: the key's release will not be seen, so it does not count as held */
function onBlur() {
  for (const cue of heldKeys.values()) transport.runtime.cancelHold(cue.id)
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
  // unsaved changes, or something on air (a reload takes it over, but ask first)
  if (show.dirty || transport.running.length) e.preventDefault()
}

catchUncaught()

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
  // what an earlier page (before a reload) still has on air: taken over, not stopped
  await transport.resume()
  startRemoteControl(show, transport, startOscControl(show, transport))
  startMidi(show, transport)
  startWallClock(show, transport)
  startTimecode(show, transport)
  startWebMedia(show)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('keyup', onKeyup)
  window.addEventListener('blur', onBlur)
  narrowQuery.addEventListener('change', onNarrowChange)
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
  window.removeEventListener('blur', onBlur)
  narrowQuery.removeEventListener('change', onNarrowChange)
  document.removeEventListener('copy', onCopy)
  document.removeEventListener('cut', onCut)
  document.removeEventListener('paste', onPaste)
  window.removeEventListener('beforeunload', onBeforeUnload)
  unlistenDrop?.()
  unlistenClose?.()
})
</script>

<template>
  <div class="app" :class="{ narrow }" @dragover="onDragOver" @dragleave.self="dropping = false" @drop="onDrop">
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
          <select class="dock-select" :value="dockCart.id" @change="dockCartId = ($event.target as HTMLSelectElement).value; ($event.target as HTMLElement).blur()">
            <option v-for="c in dockCarts" :key="c.id" :value="c.id">{{ c.name }}</option>
          </select>
          <button class="dock-edit" @click="show.setActiveList(dockCart.id)" :title="t('cart.openFull')" :aria-label="t('cart.openFull')"><Pencil :size="14" /></button>
        </template>
      </CartGrid>
    </section>
    <footer class="footer">
      <div class="mode">
        <button :class="{ on: show.canEdit }" @click="show.requestEdit()" :title="t('mode.editTitle', { key: keyLabel('BracketLeft') })"><Pencil :size="14" /> {{ t('mode.edit') }}</button>
        <button :class="{ on: !show.canEdit }" @click="show.setMode('show')" :title="t('mode.showTitle', { key: keyLabel('BracketRight') })"><MonitorPlay :size="14" /> {{ t('mode.show') }}</button>
      </div>
      <template v-if="show.canEdit">
        <button class="ghost" @click="show.undo()" :title="t('footer.undo') + ' (Ctrl+Z)'" :aria-label="t('footer.undo') + ' (Ctrl+Z)'"><Undo2 :size="15" /></button>
        <button class="ghost" @click="show.redo()" :title="t('footer.redo') + ' (Ctrl+Shift+Z)'" :aria-label="t('footer.redo') + ' (Ctrl+Shift+Z)'"><Redo2 :size="15" /></button>
        <button class="ghost" @click="inspectorOpen = !inspectorOpen" :title="t('footer.inspector') + ' (Ctrl+I)'"><PanelRight :size="15" /> <span class="lbl">{{ t('insp.title') }}</span></button>
      </template>
      <!-- the free space between the two groups: the program's version, centred in it -->
      <div class="spacer footer-version mono">CueRider {{ APP_VERSION }}</div>
      <button class="ghost" :class="{ bad: show.issueCount }" @click="dialog = 'warnings'" :title="t('warn.title') + ' (Ctrl+B)'">
        <template v-if="show.issueCount"><TriangleAlert :size="15" /> {{ show.issueCount }}<span class="lbl">&nbsp;{{ t('footer.brokenLabel') }}</span></template>
        <template v-else><CircleCheck :size="15" /> <span class="lbl">{{ t('footer.noBroken') }}</span></template>
      </button>
      <button class="ghost log-btn" :class="{ bad: appLog.unseenErrors }" @click="dialog = 'log'" :title="t('log.title')" :aria-label="appLog.unseenErrors ? t('log.unseen', { n: appLog.unseenErrors }) : t('log.title')">
        <Logs :size="15" /> <span class="lbl">{{ t('log.open') }}</span><span v-if="appLog.unseenErrors" class="log-badge">{{ appLog.unseenErrors }}</span>
      </button>
      <button class="ghost" @click="dialog = 'asrun'" :title="t('asrun.title') + ' (Ctrl+L)'"><ScrollText :size="15" /> <span class="lbl">{{ t('asrun.open') }}</span></button>
      <button class="ghost" :class="{ on: busPreviewOpen }" @click="busPreviewOpen = !busPreviewOpen" :title="t('buspv.title')"><MonitorSpeaker :size="15" /> <span class="lbl">{{ t('buspv.open') }}</span></button>
      <button class="ghost" :class="{ on: perfOpen }" @click="perfOpen = !perfOpen" :title="t('perf.title') + ' (Ctrl+Shift+P)'"><Activity :size="15" /> <span class="lbl">{{ t('perf.open') }}</span></button>
      <button class="ghost reset" @click="resetWorkspace" :title="t('footer.resetTitle')"><RotateCcw :size="15" /> <span class="lbl">{{ t('footer.reset') }}</span></button>
      <span v-if="!show.canEdit" class="badge-show">{{ t('mode.showBadge') }}</span>
    </footer>

    <SettingsDialog v-if="dialog === 'settings'" :open-at="settingsAt" @close="(dialog = null), (settingsAt = undefined)" @open="(d) => ((settingsAt = undefined), (dialog = d))" />
    <RenumberDialog v-if="dialog === 'renumber'" @close="dialog = null" />
    <WarningsDialog v-if="dialog === 'warnings'" @close="dialog = null" @relink="dialog = 'relink'" />
    <LoadToTimeDialog v-if="dialog === 'loadTime'" @close="dialog = null" />
    <PasscodeDialog v-if="show.passcodePrompt" @close="show.passcodePrompt = false" />
    <PastePropertiesDialog v-if="dialog === 'pasteProps'" @close="dialog = null" />
    <SearchPalette v-if="dialog === 'search'" @close="dialog = null" />
    <RelinkDialog v-if="dialog === 'relink'" @close="dialog = null" />
    <CollectDialog v-if="dialog === 'collect'" @close="dialog = null" />
    <AsRunDialog v-if="dialog === 'asrun'" @close="dialog = null" />
    <LogDialog v-if="dialog === 'log'" @close="dialog = null" />
    <WebImportDialog v-if="webMedia.dialog" @close="webMedia.dialog = null" @settings="(webMedia.dialog = null), (settingsAt = 'web'), (dialog = 'settings')" />
    <ContextMenu />
    <PerfPanel v-if="perfOpen" @close="perfOpen = false" />
    <BusPreview v-if="busPreviewOpen" @close="busPreviewOpen = false" />

    <div v-if="dropping" class="drop-hint">{{ t('app.dropHint') }}</div>

    <!-- announced to screen readers: errors right away (alert), notices politely (status) -->
    <div class="toasts">
      <div
        v-for="toast in transport.toasts"
        :key="toast.id"
        class="toast"
        :class="toast.kind"
        :role="toast.kind === 'error' ? 'alert' : 'status'"
      >
        <component :is="toast.kind === 'error' ? CircleAlert : Info" class="toast-ico" :size="16" />
        <span>{{ toast.text }}</span>
      </div>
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
  /* gives height back to the cue list on short windows, unchanged on full HD */
  height: clamp(180px, 30vh, 250px);
  display: flex;
  gap: 8px;
  padding: 8px;
  flex-shrink: 0;
}
.dock {
  /* proportional: On air gets room on laptops, the cart grows on large screens */
  flex: 0 0 clamp(420px, 38%, 720px);
  min-width: 0;
}
.dock-select {
  padding: 1px 6px;
  font-size: 12px;
  text-transform: none;
}
.dock-edit {
  margin-left: 4px;
  min-width: 26px;
  min-height: 24px;
  justify-content: center;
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

/* ---------- narrow window (a third of the screen): one column, top to bottom ----------
   cue list (and the inspector when opened) take the free height; On air and the docked cart
   sit below it at a size that follows the window height */
.app.narrow .main {
  flex-direction: column;
  gap: 6px;
  padding: 6px 6px 0;
}
.app.narrow .lists {
  flex: 3 1 0;
  min-height: 150px;
}
.app.narrow .main .inspector {
  width: auto;
  flex: 2 1 0;
  min-height: 150px;
}
.app.narrow .bottom {
  flex-direction: column;
  height: auto;
  gap: 6px;
  padding: 6px;
}
.app.narrow .bottom > :first-child {
  flex: 0 0 clamp(80px, 12vh, 190px);
  min-height: 0;
}
.app.narrow .dock {
  flex: 0 0 clamp(110px, 20vh, 280px);
  min-width: 0;
}
.app.narrow .footer {
  flex-wrap: wrap;
  row-gap: 2px;
  gap: 2px;
}
/* footer on one row: icons only, the words stay in the tooltips */
.app.narrow .footer .lbl {
  display: none;
}
.footer .mode {
  display: flex;
}
.log-badge {
  margin-left: 4px;
  min-width: 16px;
  padding: 0 4px;
  border-radius: 8px;
  background: var(--stop);
  color: #fff;
  font-size: 10px;
  font-weight: 700;
  line-height: 16px;
  text-align: center;
}
.footer-version {
  flex: 1;
  min-width: 0;
  text-align: center;
  font-size: 11px;
  color: var(--text-3, var(--text-2));
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  user-select: text;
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
  background: var(--accent-strong);
  border-color: var(--accent-strong);
  color: #fff;
}
.ghost {
  background: none;
  border-color: transparent;
  min-height: 26px;
  min-width: 28px;
  justify-content: center;
  padding: 3px 8px;
  font-size: 12px;
  color: var(--text-2);
}
.ghost.bad {
  color: var(--stop);
}
.footer .reset {
  color: var(--stop);
  margin-left: 12px;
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
  pointer-events: none; /* never swallow clicks meant for the dock cart below */
}
.toast {
  display: flex;
  align-items: flex-start;
  gap: 8px;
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
.toast-ico {
  margin-top: 1px;
  color: var(--accent);
}
.toast.error .toast-ico {
  color: #ff8a8e;
}
</style>
