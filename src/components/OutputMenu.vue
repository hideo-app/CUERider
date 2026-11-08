<script setup lang="ts">
/**
 * Output button of the top bar: every video bus at hand.
 * - output windows: in a window, or projected full screen on any connected screen; the
 *   ticked choice clicked again closes it
 * - NDI sources: receivers watching (or what is missing)
 * - web outputs: connected or not; a click copies the address
 */
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { AppWindow, Check, ChevronDown, Clapperboard, Copy, MonitorUp, Radio } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { videoBridge, type ScreenInfo } from '../engine/videoBridge'
import { t } from '../i18n'
import { videoFpsLabel } from '../utils/format'

const show = useShowStore()
const bridge = videoBridge()
const open = ref(false)
const root = ref<HTMLElement>()
const menuEl = ref<HTMLElement>()
const trigger = ref<HTMLButtonElement>()
const pos = ref({ top: 0, right: 0, maxHeight: 400 })
const screens = ref<ScreenInfo[]>([])
const copied = ref('')

/** output windows, each closed (null), a window ('') or the screen it fills */
const windows = computed(() => {
  void bridge.version.value
  return show.show.settings.windowOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: show.targetName(o.id), current: bridge.ready[o.id] ? (bridge.windowScreens[o.id] ?? '') : null }))
})
const anyOpen = computed(() => windows.value.some((w) => w.current !== null))
const ndiOutputs = computed(() => {
  void bridge.version.value
  return show.show.settings.ndiOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: show.targetName(o.id), format: `${o.width}×${o.height} · ${videoFpsLabel(o.fps)} fps`, state: bridge.ndi[o.id] }))
})
const obsOutputs = computed(() =>
  show.show.settings.obsOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: show.targetName(o.id), format: `${o.width}×${o.height} · ${o.fps} fps` })),
)
function ndiLine(s: { receivers: number; error: string | null } | undefined): string {
  if (!s) return ''
  if (s.error) return s.error
  return s.receivers ? t('outputMenu.receivers', { n: s.receivers }) : t('outputMenu.noReceivers')
}
const webOutputs = computed(() => {
  void bridge.version.value
  return show.show.settings.webOutputs.filter((o) => o.enabled !== false).map((o) => ({ id: o.id, name: show.targetName(o.id), url: bridge.webUrl(o.id), on: !!bridge.ready[o.id] }))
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

/** a window or a screen for an output window; the one already ticked closes it */
function pick(id: string, current: string | null, screen: string) {
  open.value = false
  if (current === screen) void bridge.closeWindow(id)
  else void bridge.openWindow(id, screen)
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
    <button ref="trigger" class="icon" :class="{ on: open, live: anyOpen }" aria-haspopup="menu" :aria-expanded="open" :title="t('top.outputTitle')" @click="toggle">
      <span v-if="anyOpen" class="dot on" aria-hidden="true"></span>{{ t('top.output') }} <ChevronDown :size="13" />
    </button>
    <Teleport to="body">
      <div v-if="open" ref="menuEl" class="menu" role="menu" :aria-label="t('top.outputTitle')" :style="{ top: pos.top + 'px', right: pos.right + 'px', maxHeight: pos.maxHeight + 'px' }">
        <template v-for="w in windows" :key="w.id">
          <div class="sec">{{ w.name }}</div>
          <button class="item" role="menuitemradio" :aria-checked="w.current === ''" :title="w.current === '' ? t('outputMenu.closeHint') : undefined" @click="pick(w.id, w.current, '')">
            <span class="ico"><AppWindow :size="15" /></span>
            <span class="lbl">{{ t('outputMenu.inWindow') }}</span>
            <Check v-if="w.current === ''" :size="14" class="check" />
          </button>
          <button
            v-for="sc in screens"
            :key="sc.id"
            class="item"
            role="menuitemradio"
            :aria-checked="w.current === sc.id"
            :title="w.current === sc.id ? t('outputMenu.closeHint') : undefined"
            @click="pick(w.id, w.current, sc.id)"
          >
            <span class="ico"><MonitorUp :size="15" /></span>
            <span class="lbl">
              {{ t('outputMenu.project', { n: sc.number }) }}
              <span class="sub">{{ t('outputMenu.screenSub', { name: sc.name || '—', w: sc.width, h: sc.height }) }}{{ sc.primary ? ' · ' + t('outputMenu.primary') : '' }}</span>
            </span>
            <Check v-if="w.current === sc.id" :size="14" class="check" />
          </button>
        </template>
        <div class="hint">{{ t('outputMenu.fullscreenHint') }}</div>

        <template v-if="obsOutputs.length">
          <div class="sec">{{ t('outputMenu.obs') }}</div>
          <div v-for="o in obsOutputs" :key="o.id" class="item info">
            <span class="ico"><Clapperboard :size="15" /></span>
            <span class="lbl">
              {{ o.name }}
              <span class="sub">{{ o.format }} · {{ t('outputMenu.obsSub') }}</span>
            </span>
          </div>
        </template>
        <template v-if="ndiOutputs.length">
          <div class="sec">{{ t('outputMenu.ndi') }}</div>
          <div v-for="o in ndiOutputs" :key="o.id" class="item info">
            <span class="ico"><Radio :size="15" :class="{ live: !!o.state?.receivers, bad: !!o.state?.error }" /></span>
            <span class="lbl">
              {{ o.name }}
              <span class="sub">{{ o.format }}{{ ndiLine(o.state) ? ' · ' + ndiLine(o.state) : '' }}</span>
            </span>
          </div>
        </template>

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
  /* many buses × screens: it scrolls, the page under it does not */
  overflow-y: auto;
  overscroll-behavior: contain;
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
.item.info {
  display: flex;
  cursor: default;
}
.live {
  color: var(--go);
}
.bad {
  color: var(--warn);
}
</style>
