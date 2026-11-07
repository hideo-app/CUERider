<script setup lang="ts">
/**
 * Output button of the top bar: a menu with the output window (in a window, or projected
 * full screen on any connected screen, or closed) and the web outputs (state, address).
 */
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { AppWindow, Check, ChevronDown, Copy, MonitorUp } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { videoBridge, type ScreenInfo } from '../engine/videoBridge'
import { t } from '../i18n'

const show = useShowStore()
const bridge = videoBridge()
const open = ref(false)
const root = ref<HTMLElement>()
const menuEl = ref<HTMLElement>()
const trigger = ref<HTMLButtonElement>()
const pos = ref({ top: 0, right: 0, maxHeight: 400 })
const screens = ref<ScreenInfo[]>([])
const copied = ref('')

/** the output window: closed (null), a window ('') or the screen it fills */
const current = computed(() => {
  void bridge.version.value
  return bridge.ready.window ? (bridge.windowScreen ?? '') : null
})
const webOutputs = computed(() => {
  void bridge.version.value
  return show.show.settings.webOutputs.map((o) => ({ id: o.id, name: show.targetName(o.id), url: bridge.webUrl(o.id), on: !!bridge.ready[o.id] }))
})

async function toggle() {
  if (!open.value && root.value) {
    const r = root.value.getBoundingClientRect()
    const top = r.bottom + 4
    pos.value = { top, right: Math.max(8, window.innerWidth - r.right), maxHeight: Math.max(160, window.innerHeight - top - 8) }
    // monitors come and go: ask each time
    screens.value = await bridge.screens()
  }
  open.value = !open.value
}

/** a window or a screen; the one already ticked closes the output window */
function pick(screen: string) {
  open.value = false
  if (current.value === screen) void bridge.closeWindow()
  else void bridge.openWindow(screen)
}
async function copy(id: string, url: string) {
  if (!url) return
  await navigator.clipboard.writeText(url)
  copied.value = id
  setTimeout(() => (copied.value = ''), 1500)
}

function outside(e: MouseEvent) {
  const n = e.target as Node
  if (open.value && !root.value?.contains(n) && !menuEl.value?.contains(n)) open.value = false
}
function close() {
  open.value = false
}
/** Esc closes the menu (capture phase: it must not reach App's Esc = panic) */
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
    <button ref="trigger" class="icon" :class="{ on: open, live: current !== null }" aria-haspopup="menu" :aria-expanded="open" :title="t('top.outputTitle')" @click="toggle">
      <span v-if="current !== null" class="dot on" aria-hidden="true"></span>{{ t('top.output') }} <ChevronDown :size="13" />
    </button>
    <Teleport to="body">
      <div v-if="open" ref="menuEl" class="menu" role="menu" :aria-label="t('top.outputTitle')" :style="{ top: pos.top + 'px', right: pos.right + 'px', maxHeight: pos.maxHeight + 'px' }">
        <div class="sec">{{ t('outputMenu.window') }}</div>
        <button class="item" role="menuitemradio" :aria-checked="current === ''" :title="current === '' ? t('outputMenu.closeHint') : undefined" @click="pick('')">
          <span class="ico"><AppWindow :size="15" /></span>
          <span class="lbl">{{ t('outputMenu.inWindow') }}</span>
          <Check v-if="current === ''" :size="14" class="check" />
        </button>
        <button v-for="sc in screens" :key="sc.id" class="item" role="menuitemradio" :aria-checked="current === sc.id" :title="current === sc.id ? t('outputMenu.closeHint') : undefined" @click="pick(sc.id)">
          <span class="ico"><MonitorUp :size="15" /></span>
          <span class="lbl">
            {{ t('outputMenu.project', { n: sc.number }) }}
            <span class="sub">{{ t('outputMenu.screenSub', { name: sc.name || '—', w: sc.width, h: sc.height }) }}{{ sc.primary ? ' · ' + t('outputMenu.primary') : '' }}</span>
          </span>
          <Check v-if="current === sc.id" :size="14" class="check" />
        </button>
        <div class="hint">{{ t('outputMenu.fullscreenHint') }}</div>

        <div class="sec">{{ t('outputMenu.web') }}</div>
        <div v-if="!webOutputs.length" class="hint">{{ t('outputMenu.noWeb') }}</div>
        <button
          v-for="o in webOutputs"
          :key="o.id"
          class="item"
          role="menuitem"
          :disabled="!o.url"
          :title="o.url ? `${t('outputMenu.copy')}: ${o.url}` : t('settings.desktopOnly')"
          @click="copy(o.id, o.url)"
        >
          <span class="ico"><span class="dot" :class="{ on: o.on }"></span></span>
          <span class="lbl">
            {{ o.name }}
            <span class="sub">{{ copied === o.id ? t('outputMenu.copied') : o.on ? t('settings.connected') : t('settings.notConnected') }}</span>
          </span>
          <Copy v-if="o.url" :size="13" class="check muted" />
        </button>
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
.dot {
  display: inline-block;
  width: 7px;
  height: 7px;
  border-radius: 50%;
  background: var(--text-3);
  margin-right: 5px;
}
.dot.on {
  background: var(--go);
}
.menu {
  position: fixed;
  z-index: 60;
  width: 280px;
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
.hint {
  font-size: 11px;
  color: var(--text-3);
  padding: 2px 8px 4px 34px;
}
.item {
  width: 100%;
  border: none;
  background: none;
  justify-content: flex-start;
  align-items: center;
  padding: 5px 8px;
}
.item:hover:not(:disabled) {
  background: var(--bg-4);
}
.ico {
  width: 18px;
  flex-shrink: 0;
  display: inline-flex;
  justify-content: center;
  color: var(--text-2);
  margin-right: 8px;
}
.ico .dot {
  margin-right: 0;
}
.lbl {
  flex: 1;
  text-align: left;
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.sub {
  font-size: 11px;
  color: var(--text-3);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.check {
  flex-shrink: 0;
  color: var(--accent);
}
.check.muted {
  color: var(--text-3);
}
</style>
