<script setup lang="ts">
import { usePopover } from '../utils/popover'
import { ChevronDown, Link, Plus } from 'lucide-vue-next'
import { webMedia } from '../engine/webMedia'
import { NEW_CUE_KEYS, type CueType } from '../types'
import { cueTypeLabel } from '../stores/show'
import CueTypeIcon from './CueTypeIcon.vue'
import { t, type MessageKey } from '../i18n'

const emit = defineEmits<{ pick: [CueType] }>()
// the menu lives in <body>: placed under the button, closed by a click outside, Esc, a resize
const { open, pos, place } = usePopover()

function toggle() {
  if (!open.value) place()
  open.value = !open.value
}

/** QLab-like grouping; Ctrl+N shortcuts in the same order as QLab where they exist */
const SECTIONS: { title: MessageKey; items: { type: CueType }[] }[] = [
  { title: 'menu.media', items: [{ type: 'audio' }, { type: 'video' }, { type: 'text' }, { type: 'mic' }] },
  { title: 'menu.structure', items: [{ type: 'group' }, { type: 'wait' }, { type: 'memo' }] },
  {
    title: 'menu.control',
    items: [{ type: 'fade' }, { type: 'start' }, { type: 'stop' }, { type: 'pause' }, { type: 'load' }, { type: 'reset' }, { type: 'devamp' }, { type: 'goto' }, { type: 'target' }, { type: 'arm' }, { type: 'disarm' }],
  },
  { title: 'menu.network', items: [{ type: 'network' }, { type: 'midi' }, { type: 'timecode' }] },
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
</script>

<template>
  <div ref="popRoot" class="menu-root">
    <button ref="popTrigger" :class="{ on: open }" aria-haspopup="menu" :aria-expanded="open" @click="toggle" :title="t('menu.allTypes')"><Plus :size="15" /> {{ t('menu.more') }} <ChevronDown :size="13" /></button>
    <Teleport to="body">
    <div v-if="open" ref="popMenu" class="menu" role="menu" :aria-label="t('menu.allTypes')" :style="{ top: pos.top + 'px', right: pos.right + 'px', maxHeight: pos.maxHeight + 'px' }">
      <template v-for="sec in SECTIONS" :key="sec.title">
        <div class="sec">{{ t(sec.title) }}</div>
        <button v-for="it in sec.items" :key="it.type" class="item" role="menuitem" @click="pick(it.type)">
          <span class="ico"><CueTypeIcon :type="it.type" /></span>
          <span class="lbl">{{ cueTypeLabel(it.type) }}</span>
          <kbd v-if="NEW_CUE_KEYS[it.type]">Ctrl+{{ NEW_CUE_KEYS[it.type] }}</kbd>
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
