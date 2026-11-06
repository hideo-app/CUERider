<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import type { CueType } from '../types'
import { cueTypeLabel } from '../stores/show'
import { TYPE_ICON } from '../utils/cueIcons'
import { t, type MessageKey } from '../i18n'

const emit = defineEmits<{ pick: [CueType] }>()
const open = ref(false)
const root = ref<HTMLElement>()

/** QLab-like grouping; Ctrl+N shortcuts in the same order as QLab where they exist */
const SECTIONS: { title: MessageKey; items: { type: CueType; key?: string }[] }[] = [
  { title: 'menu.media', items: [{ type: 'audio', key: '1' }, { type: 'video', key: '3' }, { type: 'text', key: '5' }] },
  { title: 'menu.structure', items: [{ type: 'group', key: '0' }, { type: 'wait' }, { type: 'memo' }] },
  {
    title: 'menu.control',
    items: [{ type: 'fade', key: '7' }, { type: 'start' }, { type: 'stop' }, { type: 'pause' }, { type: 'load' }, { type: 'reset' }, { type: 'devamp' }, { type: 'goto' }, { type: 'target' }, { type: 'arm' }, { type: 'disarm' }],
  },
  { title: 'menu.network', items: [{ type: 'network', key: '8' }] },
]

function pick(type: CueType) {
  open.value = false
  emit('pick', type)
}

function outside(e: MouseEvent) {
  if (open.value && root.value && !root.value.contains(e.target as Node)) open.value = false
}
onMounted(() => document.addEventListener('mousedown', outside, true))
onBeforeUnmount(() => document.removeEventListener('mousedown', outside, true))
</script>

<template>
  <div ref="root" class="menu-root">
    <button :class="{ on: open }" @click="open = !open" :title="t('menu.allTypes')">＋ {{ t('menu.more') }} ▾</button>
    <div v-if="open" class="menu">
      <template v-for="sec in SECTIONS" :key="sec.title">
        <div class="sec">{{ t(sec.title) }}</div>
        <button v-for="it in sec.items" :key="it.type" class="item" @click="pick(it.type)">
          <span class="ico">{{ TYPE_ICON[it.type] }}</span>
          <span class="lbl">{{ cueTypeLabel(it.type) }}</span>
          <kbd v-if="it.key">Ctrl+{{ it.key }}</kbd>
        </button>
      </template>
    </div>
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
  position: absolute;
  top: calc(100% + 4px);
  right: 0;
  z-index: 30;
  width: 230px;
  max-height: 70vh;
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
