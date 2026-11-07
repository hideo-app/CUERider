<script setup lang="ts">
/** The app's right-click menu (contents from openContextMenu, see utils/contextMenu) */
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { Check } from 'lucide-vue-next'
import { closeContextMenu, menuState, type MenuItem } from '../utils/contextMenu'

const el = ref<HTMLElement>()
const pos = ref({ left: 0, top: 0 })
const active = ref(-1)

function isItem(it: unknown): it is MenuItem {
  return typeof it === 'object' && it !== null && 'label' in it
}

watch(
  () => [menuState.open, menuState.x, menuState.y, menuState.items],
  async () => {
    if (!menuState.open) return
    active.value = -1
    pos.value = { left: menuState.x, top: menuState.y }
    await nextTick()
    // keep it inside the window: open to the left / upwards near the edges
    const r = el.value?.getBoundingClientRect()
    if (!r) return
    const left = menuState.x + r.width > window.innerWidth - 4 ? Math.max(4, menuState.x - r.width) : menuState.x
    const top = menuState.y + r.height > window.innerHeight - 4 ? Math.max(4, window.innerHeight - r.height - 4) : menuState.y
    pos.value = { left, top }
    el.value?.focus()
  },
)

function run(it: MenuItem) {
  if (it.disabled) return
  closeContextMenu()
  it.action?.()
}

function outside(e: MouseEvent) {
  if (menuState.open && !el.value?.contains(e.target as Node)) closeContextMenu()
}

/** Esc closes (capture: it must not reach App's Esc = panic), arrows + Enter choose */
function onKey(e: KeyboardEvent) {
  if (!menuState.open) return
  const items = menuState.items
  const enabled = items.map((it, i) => (isItem(it) && !it.disabled ? i : -1)).filter((i) => i >= 0)
  if (e.key === 'Escape') closeContextMenu()
  else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
    if (!enabled.length) return
    const at = enabled.indexOf(active.value)
    const next = e.key === 'ArrowDown' ? (at + 1) % enabled.length : (at <= 0 ? enabled.length : at) - 1
    active.value = enabled[next]
  } else if (e.key === 'Enter' || e.key === ' ') {
    const it = items[active.value]
    if (isItem(it)) run(it)
  } else return
  e.preventDefault()
  e.stopPropagation()
}

onMounted(() => {
  document.addEventListener('mousedown', outside, true)
  document.addEventListener('keydown', onKey, true)
  window.addEventListener('blur', closeContextMenu)
  window.addEventListener('resize', closeContextMenu)
  document.addEventListener('scroll', closeContextMenu, true)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', outside, true)
  document.removeEventListener('keydown', onKey, true)
  window.removeEventListener('blur', closeContextMenu)
  window.removeEventListener('resize', closeContextMenu)
  document.removeEventListener('scroll', closeContextMenu, true)
})
</script>

<template>
  <Teleport to="body">
    <div
      v-if="menuState.open"
      ref="el"
      class="ctx"
      role="menu"
      tabindex="-1"
      :style="{ left: pos.left + 'px', top: pos.top + 'px' }"
      @contextmenu.prevent
    >
      <template v-for="(it, i) in menuState.items" :key="i">
        <div v-if="it === 'sep'" class="sep" role="separator"></div>
        <div v-else-if="'section' in it" class="sec">{{ it.section }}</div>
        <button
          v-else
          class="item"
          :class="{ danger: it.danger, active: active === i }"
          role="menuitem"
          :disabled="it.disabled"
          @mouseenter="active = i"
          @click="run(it)"
        >
          <span class="ico">
            <Check v-if="it.checked" :size="14" />
            <component :is="it.icon" v-else-if="it.icon" :size="14" />
          </span>
          <span class="lbl">{{ it.label }}</span>
          <kbd v-if="it.shortcut">{{ it.shortcut }}</kbd>
        </button>
      </template>
    </div>
  </Teleport>
</template>

<style scoped>
.ctx {
  position: fixed;
  z-index: 200;
  min-width: 200px;
  max-width: 320px;
  max-height: calc(100vh - 8px);
  overflow: auto;
  background: var(--bg-3);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.5);
  padding: 4px;
  outline: none;
  font-size: 13px;
}
.sec {
  font-size: 10px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
  padding: 7px 8px 3px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.sep {
  height: 1px;
  background: var(--line);
  margin: 4px 2px;
}
.item {
  display: flex;
  align-items: center;
  width: 100%;
  border: none;
  background: none;
  justify-content: flex-start;
  gap: 8px;
  padding: 5px 8px;
  border-radius: 4px;
  text-align: left;
}
.item.active:not(:disabled) {
  background: var(--bg-4);
}
.item:disabled {
  opacity: 0.45;
}
.item.danger {
  color: var(--stop);
}
.ico {
  width: 16px;
  flex-shrink: 0;
  display: inline-flex;
  justify-content: center;
  color: var(--text-2);
}
.danger .ico {
  color: var(--stop);
}
.lbl {
  flex: 1;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
kbd {
  font-size: 11px;
  color: var(--text-3);
  background: none;
  border: none;
  padding: 0;
}
</style>
