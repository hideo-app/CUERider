<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { ChevronDown, Link, Plus } from 'lucide-vue-next'
import { webMedia } from '../engine/webMedia'
import type { CueType } from '../types'
import { cueTypeLabel } from '../stores/show'
import CueTypeIcon from './CueTypeIcon.vue'
import { t, type MessageKey } from '../i18n'

const emit = defineEmits<{ pick: [CueType] }>()
const open = ref(false)
const root = ref<HTMLElement>()
const menuEl = ref<HTMLElement>()
const trigger = ref<HTMLButtonElement>()
/** the menu lives in <body> (panels clip with overflow: hidden): placed under the button */
const pos = ref({ top: 0, right: 0, maxHeight: 400 })

function toggle() {
  if (!open.value && root.value) {
    const r = root.value.getBoundingClientRect()
    const top = r.bottom + 4
    pos.value = { top, right: Math.max(8, window.innerWidth - r.right), maxHeight: Math.max(160, window.innerHeight - top - 8) }
  }
  open.value = !open.value
}

/** QLab-like grouping; Ctrl+N shortcuts in the same order as QLab where they exist */
const SECTIONS: { title: MessageKey; items: { type: CueType; key?: string }[] }[] = [
  { title: 'menu.media', items: [{ type: 'audio', key: '1' }, { type: 'video', key: '3' }, { type: 'text', key: '5' }, { type: 'mic' }] },
  { title: 'menu.structure', items: [{ type: 'group', key: '0' }, { type: 'wait' }, { type: 'memo' }] },
  {
    title: 'menu.control',
    items: [{ type: 'fade', key: '7' }, { type: 'start' }, { type: 'stop' }, { type: 'pause' }, { type: 'load' }, { type: 'reset' }, { type: 'devamp' }, { type: 'goto' }, { type: 'target' }, { type: 'arm' }, { type: 'disarm' }],
  },
  { title: 'menu.network', items: [{ type: 'network', key: '8' }, { type: 'midi' }, { type: 'timecode' }] },
]

function pick(type: CueType) {
  open.value = false
  emit('pick', type)
}

/** audio / video from a web page (YouTube, Instagram, TikTok…) */
function fromLink() {
  open.value = false
  webMedia.dialog = { text: '' }
}

function outside(e: MouseEvent) {
  const n = e.target as Node
  if (open.value && !root.value?.contains(n) && !menuEl.value?.contains(n)) open.value = false
}
function close() {
  open.value = false
}
/** Esc closes the menu (capture phase: it must not reach App's Esc = panic while the menu is open) */
function onKey(e: KeyboardEvent) {
  if (!open.value || e.key !== 'Escape') return
  e.preventDefault()
  e.stopPropagation()
  open.value = false
  trigger.value?.focus()
}
onMounted(() => {
  document.addEventListener('mousedown', outside, true)
  document.addEventListener('keydown', onKey, true)
  window.addEventListener('resize', close)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', outside, true)
  document.removeEventListener('keydown', onKey, true)
  window.removeEventListener('resize', close)
})
</script>

<template>
  <div ref="root" class="menu-root">
    <button ref="trigger" :class="{ on: open }" aria-haspopup="menu" :aria-expanded="open" @click="toggle" :title="t('menu.allTypes')"><Plus :size="15" /> {{ t('menu.more') }} <ChevronDown :size="13" /></button>
    <Teleport to="body">
    <div v-if="open" ref="menuEl" class="menu" role="menu" :aria-label="t('menu.allTypes')" :style="{ top: pos.top + 'px', right: pos.right + 'px', maxHeight: pos.maxHeight + 'px' }">
      <template v-for="sec in SECTIONS" :key="sec.title">
        <div class="sec">{{ t(sec.title) }}</div>
        <button v-for="it in sec.items" :key="it.type" class="item" role="menuitem" @click="pick(it.type)">
          <span class="ico"><CueTypeIcon :type="it.type" /></span>
          <span class="lbl">{{ cueTypeLabel(it.type) }}</span>
          <kbd v-if="it.key">Ctrl+{{ it.key }}</kbd>
        </button>
        <button v-if="sec.title === 'menu.media'" class="item" role="menuitem" :title="t('web.fromLinkHint')" @click="fromLink">
          <span class="ico"><Link :size="13" /></span>
          <span class="lbl">{{ t('web.fromLink') }}</span>
        </button>
      </template>
    </div>
    </Teleport>
  </div>
</template>

<style scoped>
.menu-root {
  position: relative;
}
.on {
  border-color: var(--accent);
}
.menu {
  position: fixed;
  z-index: 60;
  width: 230px;
  overflow: auto;
  background: var(--bg-3);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.5);
  padding: 4px;
  text-transform: none;
  letter-spacing: 0;
}
.sec {
  font-size: 10px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
  padding: 8px 8px 3px;
}
.item {
  width: 100%;
  border: none;
  background: none;
  justify-content: flex-start;
  padding: 5px 8px;
}
.item:hover {
  background: var(--bg-4);
}
.ico {
  width: 18px;
  text-align: center;
  color: var(--text-2);
}
.lbl {
  flex: 1;
  text-align: left;
}
</style>
