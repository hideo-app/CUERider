<script setup lang="ts">
import { keyLabel } from '../utils/keyLabels'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { FilePen, FilePlus, FolderOpen, Menu, Pause, Play, Save, Settings, SlidersHorizontal, Square } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../stores/show'
import { t, intlLocale } from '../i18n'
import { useTransportStore } from '../stores/transport'
import OutputMenu from './OutputMenu.vue'
import LevelMeter from './LevelMeter.vue'
import { timecodeState } from '../engine/timecodeIn'

const emit = defineEmits<{ settings: [] }>()
const show = useShowStore()
const BUSES = computed(() => show.visibleBuses.map((id) => ({ id, label: show.busName(id) })))
const transport = useTransportStore()

const clock = ref(new Date())
const timer = setInterval(() => (clock.value = new Date()), 250)
onBeforeUnmount(() => clearInterval(timer))
const clockText = computed(() => clock.value.toLocaleTimeString(intlLocale.value, { hour12: false }))

const standby = computed(() => (show.isCart ? show.selected : show.playheadCue))

// ---------- narrow window: bus faders and show file actions live in two drop-downs ----------
const panel = ref<'levels' | 'file' | null>(null)
const toggle = (p: 'levels' | 'file') => (panel.value = panel.value === p ? null : p)
function onOutside(e: MouseEvent) {
  if (panel.value && !(e.target as HTMLElement).closest('.drop, .tools')) panel.value = null
}
/** Esc closes an open drop-down instead of reaching the panic key (only while one is open) */
function onEsc(e: KeyboardEvent) {
  if (!panel.value || e.key !== 'Escape') return
  e.preventDefault()
  e.stopPropagation()
  panel.value = null
}
/** a file action closes the menu (typing the show name does not) */
function onFileClick(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('button')) panel.value = null
}
onMounted(() => {
  document.addEventListener('mousedown', onOutside)
  document.addEventListener('keydown', onEsc, true)
})
onBeforeUnmount(() => {
  document.removeEventListener('mousedown', onOutside)
  document.removeEventListener('keydown', onEsc, true)
})
const goFlash = ref(false)
// flash only when GO actually fired something (button or Space; not swallowed by the GO lock)
watch(
  () => transport.goCount,
  () => {
    goFlash.value = true
    setTimeout(() => (goFlash.value = false), 150)
  },
)
</script>

<template>
  <header class="topbar">
    <button class="go" :class="{ flash: goFlash, preview: show.isCart }" :disabled="!standby" @click="transport.go()" :title="show.isCart ? t('top.previewTitle') : t('top.goTitle')">
      {{ show.isCart ? t('top.preview') : 'GO' }}
    </button>

    <div class="standby">
      <div class="label">{{ t('top.standby') }} <kbd>{{ t('key.space') }}</kbd></div>
      <div v-if="standby" class="cue">
        <span class="num mono">{{ standby.number || '—' }}</span>
        <span class="name" :title="standby.name">{{ standby.name || cueTypeLabel(standby.type) }}</span>
      </div>
      <div v-else class="cue muted">{{ t('top.endOfList') }}</div>
      <div v-if="standby?.notes" class="notes" :title="standby.notes">{{ standby.notes }}</div>
    </div>

    <div class="transport">
      <button class="danger big" @click="transport.panic()" :title="t('top.stopAllTitle')"><Square :size="15" fill="currentColor" /> {{ t('top.stopAll') }} <kbd>Esc</kbd></button>
      <button class="big" :class="{ active: transport.allPaused }" @click="transport.togglePauseAll()" :title="t('top.pauseTitle')">
        <component :is="transport.allPaused ? Play : Pause" :size="15" fill="currentColor" />
        {{ transport.allPaused ? t('top.resume') : t('top.pause') }} <kbd>{{ keyLabel(transport.allPaused ? 'BracketRight' : 'BracketLeft') }}</kbd>
      </button>
    </div>

    <div v-if="show.show.settings.timecode.enabled" class="tc-in" :class="{ running: timecodeState.running }" :title="t('top.timecodeTitle')" role="status">
      <span class="tc-label">TC</span>
      <span class="mono">{{ timecodeState.text || '--:--:--:--' }}</span>
    </div>

    <div class="buses drop" :class="{ open: panel === 'levels' }">
      <div v-for="b in BUSES" :key="b.id" class="bus" :title="t('top.busTitle', { bus: b.label })">
        <div class="row">
          <span class="bus-name">{{ b.label }}</span>
          <span class="mono">{{ show.show.settings.buses[b.id].volume.toFixed(1) }} dB</span>
        </div>
        <input
          type="range"
          min="-40"
          max="10"
          step="0.5"
          v-model.number="show.show.settings.buses[b.id].volume"
          :aria-label="b.label"
          :aria-valuetext="show.show.settings.buses[b.id].volume.toFixed(1) + ' dB'"
          @pointerup="($event.target as HTMLElement).blur()"
          @dblclick="show.show.settings.buses[b.id].volume = 0"
        />
        <LevelMeter :bus="b.id" />
      </div>
    </div>

    <div class="clock mono">{{ clockText }}</div>

    <!-- narrow window only: open the bus faders / the show file actions -->
    <div class="tools">
      <button
        class="icon"
        :class="{ on: panel === 'levels' }"
        :aria-expanded="panel === 'levels'"
        :title="t('top.levels')"
        :aria-label="t('top.levels')"
        @click="toggle('levels')"
      >
        <SlidersHorizontal :size="16" />
      </button>
      <button
        class="icon"
        :class="{ on: panel === 'file' }"
        :aria-expanded="panel === 'file'"
        :title="t('top.menu')"
        :aria-label="t('top.menu')"
        @click="toggle('file')"
      >
        <Menu :size="16" />
      </button>
    </div>

    <div class="file drop" :class="{ open: panel === 'file' }" @click="onFileClick">
      <input class="show-name" v-model="show.show.name" :title="t('top.showName')" />
      <div class="row">
        <button class="icon" :disabled="transport.running.length > 0" @click="show.newShow()" :title="transport.running.length ? t('top.stopFirst') : t('top.new') + ' (Ctrl+N)'" :aria-label="t('top.new')"><FilePlus :size="16" /></button>
        <button class="icon" :disabled="transport.running.length > 0" @click="show.open()" :title="transport.running.length ? t('top.stopFirst') : t('top.open') + ' (Ctrl+O)'" :aria-label="t('top.open')"><FolderOpen :size="16" /></button>
        <button class="icon save" @click="show.save()" :title="t('top.save') + ' (Ctrl+S)'" :aria-label="t('top.save')"><Save :size="16" /><span v-if="show.dirty" class="dirty" aria-hidden="true"></span></button>
        <button class="icon" @click="show.save(true)" :title="t('top.saveAs') + '… (Ctrl+Shift+S)'" :aria-label="t('top.saveAs')"><FilePen :size="16" /></button>
        <OutputMenu />
        <button class="icon" @click="emit('settings')" :title="t('settings.title')" :aria-label="t('settings.title')"><Settings :size="16" /></button>
      </div>
    </div>
  </header>
</template>

<style scoped>
/* unsaved changes: a dot on the Save icon */
.icon.save {
  position: relative;
}
.icon.save .dirty {
  position: absolute;
  top: 3px;
  right: 3px;
  width: 6px;
  height: 6px;
  border-radius: 50%;
  background: var(--warn, #e0a030);
}
.tc-in {
  display: flex;
  flex-direction: column;
  align-items: flex-start;
  justify-content: center;
  padding: 0 10px;
  border-left: 1px solid var(--line);
  color: var(--text-3);
  font-size: 15px;
  white-space: nowrap;
}
.tc-in .tc-label {
  font-size: 10px;
  letter-spacing: 0.06em;
}
.tc-in.running {
  color: var(--go);
}
.topbar {
  display: flex;
  align-items: stretch;
  gap: 10px;
  min-width: 0;
  padding: 10px 12px;
  background: var(--bg-2);
  border-bottom: 1px solid var(--line);
}
.go {
  width: 132px;
  font-size: 34px;
  font-weight: 800;
  letter-spacing: 0.04em;
  justify-content: center;
  background: var(--go-dark);
  border: 2px solid var(--go);
  color: #fff;
  border-radius: 10px;
  transition: transform 0.08s, background 0.08s;
}
.go:hover:not(:disabled) {
  background: var(--go-hover);
}
.go.preview {
  font-size: 18px;
  background: #3b2a5c;
  border-color: #8e4ec6;
}
.go.flash {
  background: #7dffb0;
  transform: scale(0.97);
}
.go {
  flex-shrink: 0;
}
.standby {
  flex: 1 1 260px;
  min-width: 160px;
  max-width: 760px;
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 2px;
  padding: 4px 12px;
  border-left: 3px solid var(--accent);
  background: var(--bg-3);
  border-radius: 0 8px 8px 0;
}
.standby .label {
  color: var(--text-2);
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
}
.standby .cue {
  font-size: 20px;
  font-weight: 600;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.standby .num {
  color: var(--accent);
  margin-right: 10px;
}
.standby .notes {
  color: var(--warn);
  font-size: 12px;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.transport {
  display: flex;
  flex-direction: column;
  gap: 6px;
  justify-content: center;
  flex-shrink: 0;
}
.big {
  min-width: 140px;
  justify-content: space-between;
}
.active {
  background: #4a3a10;
  border-color: var(--warn);
}
.buses {
  /* each bus column is 150px when there is room and gives way down to 96px (never under the clock) */
  display: grid;
  grid-auto-flow: column;
  grid-auto-columns: minmax(96px, 150px);
  gap: 12px;
  align-items: center;
  flex: 0 1 auto;
  margin-left: auto;
  /* any number of buses: past the room there is, the faders scroll sideways */
  min-width: 0;
  overflow-x: auto;
  scrollbar-width: thin;
}
.bus {
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 3px;
  min-width: 0;
}
.bus input {
  width: 100%;
}
.bus-name {
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-2);
  font-weight: 600;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.bus .row .mono {
  flex-shrink: 0;
}
.row {
  display: flex;
  gap: 4px;
  justify-content: space-between;
  align-items: center;
}
.clock {
  font-size: 28px;
  align-self: center;
  color: var(--text);
  padding: 0 6px;
  flex-shrink: 0;
  white-space: nowrap;
}
.file {
  display: flex;
  flex-direction: column;
  gap: 6px;
  justify-content: center;
  /* keeps one row of buttons while standby/buses can still give way; may wrap only on narrow windows (below) */
  flex: 0 0 auto;
  min-width: 0;
  max-width: 420px;
}
.file .row {
  flex-wrap: wrap;
  justify-content: flex-end;
  row-gap: 4px;
}
.show-name {
  font-weight: 600;
  min-width: 0;
}
@media (max-width: 1279px) {
  .big {
    min-width: 0;
  }
  .big kbd {
    display: none;
  }
  .topbar {
    gap: 8px;
  }
  .file {
    flex-shrink: 1;
  }
  .clock {
    font-size: 22px;
    padding: 0;
  }
  .file .row button {
    padding: 2px 6px;
  }
}

.tools {
  display: none;
}

/* narrow window (a third of the screen, same breakpoint as App.vue): two short rows with only
   what the show needs — GO | standby + clock / Stop all, Pause, Levels, Menu.
   Bus faders and the show file actions open as drop-downs under the bar. */
@media (max-width: 820px) {
  .topbar {
    position: relative;
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    grid-template-areas:
      'go standby clock'
      'go transport tools';
    gap: 6px 8px;
    padding: 6px 8px;
  }
  .go {
    grid-area: go;
    width: 76px;
    min-height: 0;
    font-size: 24px;
  }
  .standby {
    grid-area: standby;
    min-width: 0;
    max-width: none;
    padding: 2px 8px;
  }
  .standby .label {
    font-size: 10px;
  }
  .standby .cue {
    font-size: 16px;
  }
  .standby .num {
    margin-right: 6px;
  }
  .clock {
    grid-area: clock;
    align-self: center;
    font-size: 18px;
    padding: 0;
  }
  .transport {
    grid-area: transport;
    flex-direction: row;
    gap: 6px;
    min-width: 0;
  }
  .transport .big {
    flex: 1 1 0;
    min-width: 0;
    justify-content: center;
    padding: 4px 6px;
  }
  .tools {
    grid-area: tools;
    display: flex;
    gap: 6px;
  }
  .tools button.on {
    background: var(--bg-4);
    border-color: var(--accent);
  }

  /* the drop-downs: hidden until opened, then a panel under the bar */
  .drop {
    display: none;
  }
  .drop.open {
    position: absolute;
    top: 100%;
    right: 6px;
    left: 6px;
    z-index: 40;
    margin: 4px 0 0;
    padding: 10px;
    background: var(--bg-2);
    border: 1px solid var(--line-strong);
    border-radius: 8px;
    box-shadow: 0 8px 28px rgba(0, 0, 0, 0.5);
  }
  .buses.open {
    display: grid;
    grid-auto-flow: row;
    grid-template-columns: 1fr;
    grid-auto-columns: unset;
    gap: 10px;
    overflow-x: visible;
    max-height: 70vh;
    overflow-y: auto;
  }
  .file.open {
    display: flex;
    flex-direction: column;
    gap: 8px;
    max-width: none;
  }
  .file.open .row {
    flex-wrap: wrap;
    justify-content: flex-start;
    gap: 6px;
  }
}
</style>
