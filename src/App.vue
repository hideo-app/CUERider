<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { useShowStore } from './stores/show'
import { useTransportStore } from './stores/transport'
import { eventToHotkey } from './utils/format'
import { fileToPicked, onNativeFileDrop } from './platform'
import { videoBridge } from './engine/videoBridge'
import { t } from './i18n'
import TopBar from './components/TopBar.vue'
import CueList from './components/CueList.vue'
import Inspector from './components/Inspector.vue'
import ActiveCues from './components/ActiveCues.vue'
import CartWall from './components/CartWall.vue'
import SettingsDialog from './components/SettingsDialog.vue'

const show = useShowStore()
const transport = useTransportStore()
const settingsOpen = ref(false)
const dropping = ref(false)

/** returns true if the hotkey was handled */
function handleHotkey(hk: string): boolean {
  switch (hk) {
    case 'Space':
      transport.go()
      return true
    case 'Escape':
      transport.stopAll()
      return true
  }
  // per-cue and cart hotkeys take precedence over the remaining built-ins
  const cue = show.cues.find((c) => c.hotkey === hk)
  if (cue) {
    transport.fire(cue)
    return true
  }
  const slot = show.show.cart.find((s) => s.hotkey === hk && s.file)
  if (slot) {
    transport.fireCart(slot)
    return true
  }
  switch (hk) {
    case 'P':
      transport.togglePauseAll()
      return true
    case 'ArrowUp':
      show.movePlayhead(-1)
      return true
    case 'ArrowDown':
      show.movePlayhead(1)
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
      show.selectedIds = show.cues.map((c) => c.id)
      return true
  }
  return false
}

function onKeydown(e: KeyboardEvent) {
  const t = e.target as HTMLElement
  const typing = (t.tagName === 'INPUT' && !(t as HTMLInputElement).readOnly && !['range', 'checkbox'].includes((t as HTMLInputElement).type)) || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT'
  if (typing) {
    if (e.key === 'Escape') t.blur()
    // allow save while editing a field
    if ((e.ctrlKey || e.metaKey) && e.code === 'KeyS') {
      e.preventDefault()
      t.blur()
      show.save(e.shiftKey)
    }
    return
  }
  if (t.classList.contains('hotkey')) return // HotkeyInput is capturing
  if (e.repeat && e.code === 'Space') {
    e.preventDefault()
    return
  }
  const hk = eventToHotkey(e)
  if (!hk) return
  if (handleHotkey(hk)) {
    e.preventDefault()
    // keep Space from "clicking" a focused button
    if (document.activeElement instanceof HTMLButtonElement) document.activeElement.blur()
  }
}

// browser-mode drag & drop (in Tauri the native handler gives real paths)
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
  if (files.length) show.addMediaFiles(files.map(fileToPicked))
}

let unlistenDrop: (() => void) | null = null

function onBeforeUnload(e: BeforeUnloadEvent) {
  if (show.dirty) e.preventDefault()
}

onMounted(async () => {
  show.restoreAutosave()
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('beforeunload', onBeforeUnload)
  videoBridge().onKey = (hk) => handleHotkey(hk)
  unlistenDrop = await onNativeFileDrop((paths) => show.addMediaFiles(paths.map((p) => ({ file: p, name: p.split(/[\\/]/).pop() ?? p }))))
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('beforeunload', onBeforeUnload)
  unlistenDrop?.()
})
</script>

<template>
  <div class="app" @dragover="onDragOver" @dragleave.self="dropping = false" @drop="onDrop">
    <TopBar @settings="settingsOpen = true" />
    <main class="main">
      <CueList />
      <Inspector />
    </main>
    <footer class="bottom">
      <ActiveCues />
      <CartWall />
    </footer>

    <SettingsDialog v-if="settingsOpen" @close="settingsOpen = false" />

    <div v-if="dropping" class="drop-hint">{{ t('app.dropHint') }}</div>

    <div class="toasts">
      <div v-for="t in transport.toasts" :key="t.id" class="toast" :class="t.kind">{{ t.text }}</div>
      <div v-if="show.lastError" class="toast error" @click="show.lastError = ''">{{ show.lastError }}</div>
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
.bottom {
  height: 270px;
  display: flex;
  gap: 8px;
  padding: 8px;
  flex-shrink: 0;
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
  bottom: 14px;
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
  cursor: pointer;
}
</style>
