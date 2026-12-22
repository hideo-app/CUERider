<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { ChevronDown, ChevronUp, LogOut, OctagonX, Pause, Play, Square } from 'lucide-vue-next'
import { t } from '../i18n'
import { formatDb, formatTime, SILENCE_DB } from '../utils/format'
import CueTypeIcon from '../components/CueTypeIcon.vue'
import { connect, forgetKey, link, reconnect, send, useKey } from './connection'
import type { RemoteCue, RemoteListState, RemoteRunning } from './protocol'

onMounted(connect)

const canOperate = computed(() => link.role !== 'view')
const state = computed(() => link.state)
const live = computed(() => link.live)

// ---------- lists ----------
/** the list shown: the operator's at first, then the one picked here */
const pickedList = ref<string | null>(null)
const lists = computed(() => state.value?.lists ?? [])
const shownList = computed<RemoteListState | undefined>(
  () => lists.value.find((l) => l.id === pickedList.value) ?? lists.value.find((l) => l.id === live.value?.activeListId) ?? lists.value[0],
)
const cueById = computed(() => {
  const m = new Map<string, RemoteCue>()
  for (const l of lists.value) for (const c of l.cues) m.set(c.id, c)
  return m
})
const activeList = computed(() => lists.value.find((l) => l.id === live.value?.activeListId))
const standby = computed(() => {
  const id = activeList.value ? live.value?.playheads[activeList.value.id] : null
  return id ? cueById.value.get(id) : undefined
})

/** cue id → its newest instance */
const runningByCue = computed(() => {
  const m = new Map<string, RemoteRunning>()
  for (const r of live.value?.running ?? []) m.set(r.cueId, r)
  return m
})
const onAir = computed(() => (live.value?.running ?? []).filter((r) => r.top))

function progress(r: RemoteRunning): number {
  if (r.state === 'prewait') return r.prewaitDuration ? r.prewaitElapsed / r.prewaitDuration : 0
  return r.duration ? Math.min(1, r.elapsed / r.duration) : 0
}
/** a loop or a cue without a length has no progress to show */
function hasBar(r: RemoteRunning): boolean {
  return r.state === 'prewait' ? r.prewaitDuration > 0 : !r.loop && r.duration > 0
}
function remaining(r: RemoteRunning): string {
  if (r.state === 'prewait') return '−' + formatTime(Math.max(0, r.prewaitDuration - r.prewaitElapsed))
  if (r.loop || !r.duration) return formatTime(r.elapsed)
  return '−' + formatTime(Math.max(0, r.duration - r.elapsed))
}

// ---------- commands ----------
const cueAddr = (id: string, what: string) => `/cue_id/${encodeURIComponent(id)}/${what}`

function toggleCue(c: RemoteCue) {
  if (!canOperate.value) return
  send(cueAddr(c.id, runningByCue.value.has(c.id) ? 'stop' : 'start'))
}
/** a cart pad held for 3 s: its cue plays in loop, and the tap that ends the hold does nothing */
const HOLD_LOOP_MS = 3000
let holdTimer: ReturnType<typeof setTimeout> | undefined
let heldPad = false
function padDown(c: RemoteCue) {
  padUp()
  heldPad = false
  if (!canOperate.value || (c.type !== 'audio' && c.type !== 'video')) return
  holdTimer = setTimeout(() => {
    heldPad = true
    send(cueAddr(c.id, 'loop'))
  }, HOLD_LOOP_MS)
}
function padUp() {
  clearTimeout(holdTimer)
}
function padTap(c: RemoteCue) {
  if (!heldPad) toggleCue(c)
  heldPad = false
}
onBeforeUnmount(padUp)
function standbyCue(c: RemoteCue) {
  if (!canOperate.value || shownList.value?.kind !== 'list') return
  send('/playheadId', [c.id])
}
function pauseOrResume(r: RemoteRunning) {
  send(cueAddr(r.cueId, r.state === 'paused' ? 'resume' : 'pause'))
}

/** Stop all and Panic: a second tap within 2 s (a phone in a pocket) */
const armed = ref<string | null>(null)
let armTimer: ReturnType<typeof setTimeout> | undefined
function confirmTap(what: string, address: string) {
  if (armed.value === what) {
    armed.value = null
    clearTimeout(armTimer)
    send(address)
    return
  }
  armed.value = what
  clearTimeout(armTimer)
  armTimer = setTimeout(() => (armed.value = null), 2000)
}

// ---------- faders ----------
/** what a finger holds: its value wins over the app's until let go */
const held = ref<{ cueId: string; db: number } | null>(null)
let lastSent = 0
let pending: ReturnType<typeof setTimeout> | undefined
function faderValue(r: RemoteRunning): number {
  return held.value?.cueId === r.cueId ? held.value.db : (r.level ?? 0)
}
function onFader(r: RemoteRunning, ev: Event) {
  const db = Number((ev.target as HTMLInputElement).value)
  held.value = { cueId: r.cueId, db }
  // at most ~25 a second; the last one always goes
  const now = performance.now()
  clearTimeout(pending)
  if (now - lastSent > 40) {
    lastSent = now
    send(cueAddr(r.cueId, 'liveLevel'), [db])
  } else pending = setTimeout(() => send(cueAddr(r.cueId, 'liveLevel'), [db]), 40)
}
function releaseFader() {
  // the app's value takes over once it has the last one
  setTimeout(() => (held.value = null), 300)
}

// ---------- carts ----------
const cartCells = computed(() => {
  const l = shownList.value
  if (!l || l.kind !== 'cart') return []
  const cells: (RemoteCue | null)[] = Array.from({ length: l.rows * l.cols }, () => null)
  for (const c of l.cues) {
    if (c.depth || !c.cartPos) continue
    const i = c.cartPos.row * l.cols + c.cartPos.col
    if (i >= 0 && i < cells.length) cells[i] = c
  }
  return cells
})

// ---------- keyboard (a PC): Space GO, ↑ ↓ standby, P pause / resume, Esc Esc panic ----------
const canGo = computed(() => link.status === 'online' && activeList.value?.kind === 'list' && !!standby.value)
function onKey(e: KeyboardEvent) {
  if (!canOperate.value || link.status !== 'online' || e.ctrlKey || e.metaKey || e.altKey) return
  const el = e.target as HTMLElement | null
  // typing a key, or a fader moved with the arrows
  if (el?.tagName === 'INPUT' && (el as HTMLInputElement).type !== 'checkbox') return
  switch (e.key) {
    case ' ':
      e.preventDefault()
      if (!e.repeat && canGo.value) send('/go')
      break
    case 'ArrowUp':
      e.preventDefault()
      send('/playhead/previous')
      break
    case 'ArrowDown':
      e.preventDefault()
      send('/playhead/next')
      break
    case 'p':
    case 'P':
      if (!e.repeat) send(live.value?.paused ? '/resume' : '/pause')
      break
    case 'Escape':
      if (!e.repeat) confirmTap('panic', '/panic')
      break
  }
}
onMounted(() => window.addEventListener('keydown', onKey))
onBeforeUnmount(() => window.removeEventListener('keydown', onKey))

// ---------- key ----------
const typedKey = ref('')
const keyError = ref(false)
function submitKey() {
  keyError.value = !useKey(typedKey.value)
  if (!keyError.value) typedKey.value = ''
}

// the page title follows the show
watch(
  () => state.value?.name,
  (n) => (document.title = n ? `${n} · CueRider Remote` : 'CueRider Remote'),
)
</script>

<template>
  <div class="remote">
    <header class="top">
      <div class="title">
        <span class="dot" :class="link.status" :title="t(`remote.page.status.${link.status}`)"></span>
        <strong>{{ state?.name || 'CueRider' }}</strong>
      </div>
      <div class="badges">
        <span v-if="live" class="badge" :class="live.mode">{{ live.mode === 'show' ? t('remote.page.showMode') : t('remote.page.editMode') }}</span>
        <span v-if="link.status === 'online'" class="badge role">{{ t(`remote.role.${link.role}`) }}</span>
        <button v-if="link.status !== 'nokey'" class="icon-btn" :title="t('remote.page.forget')" :aria-label="t('remote.page.forget')" @click="forgetKey"><LogOut :size="16" /></button>
      </div>
    </header>

    <!-- no key, or a refused one -->
    <section v-if="link.status === 'nokey' || link.status === 'denied'" class="key-panel">
      <p v-if="link.status === 'denied'" class="error">{{ t('remote.page.denied') }}</p>
      <p>{{ t('remote.page.noKey') }}</p>
      <form class="key-form" @submit.prevent="submitKey">
        <input v-model="typedKey" :placeholder="t('remote.page.pasteKey')" autocomplete="off" autocapitalize="off" spellcheck="false" :aria-label="t('remote.page.pasteKey')" />
        <button type="submit">{{ t('remote.page.connect') }}</button>
      </form>
      <p v-if="keyError" class="error small">{{ t('remote.page.badKey') }}</p>
    </section>

    <template v-else>
      <p v-if="link.status === 'replaced'" class="banner replaced">
        <span>{{ t('remote.page.replaced') }}</span>
        <button @click="reconnect">{{ t('remote.page.takeBack') }}</button>
      </p>
      <p v-else-if="link.status !== 'online'" class="banner">{{ t(`remote.page.status.${link.status}`) }}</p>

      <div class="layout">
      <div class="side">
      <!-- GO and the transport -->
      <section v-if="canOperate && state" class="transport" :class="{ stale: link.status !== 'online' }">
        <div class="standby">
          <span class="muted small">{{ activeList?.kind === 'cart' ? activeList.name : t('remote.page.standby', { list: activeList?.name ?? '' }) }}</span>
          <span class="standby-cue">
            <template v-if="standby"><span class="num">{{ standby.number }}</span> {{ standby.name || t('remote.page.unnamed') }}</template>
            <span v-else class="muted">—</span>
          </span>
        </div>
        <button class="go" :disabled="!canGo" :title="t('remote.page.goKey')" aria-keyshortcuts="Space" @click="send('/go')">GO</button>
        <div class="transport-row">
          <button :title="t('remote.page.prev') + ' (↑)'" :aria-label="t('remote.page.prev')" aria-keyshortcuts="ArrowUp" @click="send('/playhead/previous')"><ChevronUp :size="20" /></button>
          <button :title="t('remote.page.nextCue') + ' (↓)'" :aria-label="t('remote.page.nextCue')" aria-keyshortcuts="ArrowDown" @click="send('/playhead/next')"><ChevronDown :size="20" /></button>
          <button :title="'P'" aria-keyshortcuts="P" @click="send(live?.paused ? '/resume' : '/pause')">
            <component :is="live?.paused ? Play : Pause" :size="18" /> {{ live?.paused ? t('remote.page.resume') : t('remote.page.pause') }}
          </button>
          <button class="stop" :class="{ armed: armed === 'stop' }" @click="confirmTap('stop', '/stop')">
            <Square :size="16" /> {{ armed === 'stop' ? t('remote.page.again') : t('remote.page.stopAll') }}
          </button>
          <button class="panic" :class="{ armed: armed === 'panic' }" :title="t('remote.page.panic') + ' (Esc Esc)'" aria-keyshortcuts="Escape" @click="confirmTap('panic', '/panic')">
            <OctagonX :size="18" /> {{ armed === 'panic' ? t('remote.page.again') : t('remote.page.panic') }}
          </button>
        </div>
        <p class="keys muted small">{{ t('remote.page.keys') }}</p>
      </section>

      <!-- on air -->
      <section v-if="state" class="on-air">
        <h2>{{ t('remote.page.onAir') }}</h2>
        <p v-if="!onAir.length" class="muted small">{{ t('remote.page.nothing') }}</p>
        <div v-for="r in onAir" :key="r.iid" class="running" :class="r.state">
          <div class="running-head">
            <span class="swatch" :style="{ background: cueById.get(r.cueId)?.color ?? 'var(--line)' }"></span>
            <CueTypeIcon v-if="cueById.get(r.cueId)" :type="cueById.get(r.cueId)!.type" :size="15" />
            <span class="num">{{ cueById.get(r.cueId)?.number }}</span>
            <span class="name">{{ cueById.get(r.cueId)?.name || t('remote.page.unnamed') }}</span>
            <span class="time mono">{{ remaining(r) }}</span>
            <template v-if="canOperate">
              <button class="icon-btn" :aria-label="r.state === 'paused' ? t('remote.page.resume') : t('remote.page.pause')" @click="pauseOrResume(r)">
                <component :is="r.state === 'paused' ? Play : Pause" :size="18" />
              </button>
              <button class="icon-btn stop" :aria-label="t('remote.page.stop')" @click="send(cueAddr(r.cueId, 'stop'))"><Square :size="16" /></button>
            </template>
          </div>
          <div class="bar" :class="{ prewait: r.state === 'prewait' }"><span :style="{ width: progress(r) * 100 + '%' }"></span></div>
          <label v-if="r.level !== undefined" class="fader">
            <span class="muted small">{{ t('remote.page.level') }}</span>
            <input
              type="range"
              :min="SILENCE_DB"
              max="12"
              step="0.5"
              :value="faderValue(r)"
              :disabled="!canOperate"
              :aria-label="t('remote.page.level')"
              @input="onFader(r, $event)"
              @change="releaseFader"
              @pointerup="releaseFader"
            />
            <span class="db mono">{{ formatDb(faderValue(r)) }}</span>
          </label>
        </div>
      </section>
      </div>

      <!-- lists -->
      <section v-if="state" class="lists">
        <nav class="tabs" role="tablist">
          <button
            v-for="l in lists"
            :key="l.id"
            role="tab"
            :aria-selected="shownList?.id === l.id"
            :class="{ on: shownList?.id === l.id }"
            @click="pickedList = l.id"
          >
            {{ l.name }}<span v-if="l.id === live?.activeListId" class="active-mark" :title="t('remote.page.activeList')">●</span>
          </button>
        </nav>

        <p v-if="shownList && !shownList.cues.length" class="muted small">{{ t('remote.page.empty') }}</p>

        <!-- a cue list -->
        <ul v-if="shownList?.kind === 'list'" class="cues">
          <li
            v-for="c in shownList.cues"
            :key="c.id"
            class="cue"
            :class="{ 'is-standby': live?.playheads[shownList.id] === c.id, 'is-playing': runningByCue.has(c.id), disarmed: !c.armed }"
            :style="{ '--depth': c.depth }"
          >
            <button class="cue-main" :disabled="!canOperate" :title="t('remote.page.setStandby')" @click="standbyCue(c)">
              <span class="swatch" :style="{ background: c.color }"></span>
              <CueTypeIcon :type="c.type" :size="15" />
              <span class="num">{{ c.number }}</span>
              <span class="name">{{ c.name || t('remote.page.unnamed') }}</span>
            </button>
            <button v-if="canOperate" class="icon-btn" :class="{ stop: runningByCue.has(c.id) }" :aria-label="runningByCue.has(c.id) ? t('remote.page.stop') : t('remote.page.start')" @click="toggleCue(c)">
              <component :is="runningByCue.has(c.id) ? Square : Play" :size="16" />
            </button>
            <div v-if="runningByCue.has(c.id) && hasBar(runningByCue.get(c.id)!)" class="bar thin"><span :style="{ width: progress(runningByCue.get(c.id)!) * 100 + '%' }"></span></div>
          </li>
        </ul>

        <!-- a cart -->
        <div v-else-if="shownList?.kind === 'cart'" class="cart" :style="{ gridTemplateColumns: `repeat(${shownList.cols}, minmax(0, 1fr))` }">
          <template v-for="(c, i) in cartCells" :key="c?.id ?? 'empty' + i">
            <button
              v-if="c"
              class="cart-cell"
              :class="{ 'is-playing': runningByCue.has(c.id), disarmed: !c.armed }"
              :style="{ '--cue': c.color }"
              :disabled="!canOperate"
              @pointerdown="padDown(c)"
              @pointerup="padUp"
              @pointerleave="padUp"
              @pointercancel="padUp"
              @contextmenu.prevent
              @click="padTap(c)"
            >
              <span class="num">{{ c.number }}</span>
              <span class="name">{{ c.name || t('remote.page.unnamed') }}</span>
              <span v-if="runningByCue.has(c.id)" class="time mono">{{ remaining(runningByCue.get(c.id)!) }}</span>
              <span v-if="runningByCue.has(c.id) && hasBar(runningByCue.get(c.id)!)" class="bar thin"><span :style="{ width: progress(runningByCue.get(c.id)!) * 100 + '%' }"></span></span>
            </button>
            <span v-else class="cart-cell empty"></span>
          </template>
        </div>
      </section>
      </div>

      <p v-if="!state && link.status === 'online'" class="muted small center">{{ t('remote.page.status.connecting') }}</p>
    </template>
  </div>
</template>
