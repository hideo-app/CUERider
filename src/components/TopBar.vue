<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import { Pause, Play, Settings, Square } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../stores/show'
import { t, intlLocale } from '../i18n'
import { useTransportStore } from '../stores/transport'
import { videoBridge } from '../engine/videoBridge'
import LevelMeter from './LevelMeter.vue'

const emit = defineEmits<{ settings: [] }>()
const show = useShowStore()
const BUSES = computed(() => show.visibleBuses.map((id) => ({ id, label: show.busName(id) })))
const transport = useTransportStore()

const clock = ref(new Date())
const timer = setInterval(() => (clock.value = new Date()), 250)
onBeforeUnmount(() => clearInterval(timer))
const clockText = computed(() => clock.value.toLocaleTimeString(intlLocale.value, { hour12: false }))

const standby = computed(() => (show.isCart ? show.selected : show.playheadCue))
const goFlash = ref(false)
function go() {
  transport.go()
  goFlash.value = true
  setTimeout(() => (goFlash.value = false), 150)
}
</script>

<template>
  <header class="topbar">
    <button class="go" :class="{ flash: goFlash, preview: show.isCart }" :disabled="!standby" @click="go" :title="show.isCart ? t('top.previewTitle') : t('top.goTitle')">
      {{ show.isCart ? t('top.preview') : 'GO' }}
    </button>

    <div class="standby">
      <div class="label">{{ t('top.standby') }} <kbd>{{ t('key.space') }}</kbd></div>
      <div v-if="standby" class="cue">
        <span class="num mono">{{ standby.number || '—' }}</span>
        <span class="name">{{ standby.name || cueTypeLabel(standby.type) }}</span>
      </div>
      <div v-else class="cue muted">{{ t('top.endOfList') }}</div>
      <div v-if="standby?.notes" class="notes">{{ standby.notes }}</div>
    </div>

    <div class="transport">
      <button class="danger big" @click="transport.panic()" :title="t('top.stopAllTitle')"><Square :size="15" fill="currentColor" /> {{ t('top.stopAll') }} <kbd>Esc</kbd></button>
      <button class="big" :class="{ active: transport.allPaused }" @click="transport.togglePauseAll()" :title="t('top.pauseTitle')">
        <component :is="transport.allPaused ? Play : Pause" :size="15" fill="currentColor" />
        {{ transport.allPaused ? t('top.resume') : t('top.pause') }} <kbd>{{ transport.allPaused ? ']' : '[' }}</kbd>
      </button>
    </div>

    <div class="spacer"></div>

    <div class="buses">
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
          @dblclick="show.show.settings.buses[b.id].volume = 0"
        />
        <LevelMeter :bus="b.id" />
      </div>
    </div>

    <div class="clock mono">{{ clockText }}</div>

    <div class="file">
      <input class="show-name" v-model="show.show.name" :title="t('top.showName')" />
      <div class="row">
        <button class="icon" @click="show.newShow()" :title="t('top.new') + ' (Ctrl+N)'">{{ t('top.new') }}</button>
        <button class="icon" @click="show.open()" :title="t('top.open') + ' (Ctrl+O)'">{{ t('top.open') }}</button>
        <button class="icon" @click="show.save()" :title="t('top.save') + ' (Ctrl+S)'">{{ t('top.save') }}{{ show.dirty ? ' •' : '' }}</button>
        <button class="icon" @click="show.save(true)" :title="t('top.saveAs') + ' (Ctrl+Shift+S)'">{{ t('top.saveAs') }}…</button>
        <button class="icon" @click="videoBridge().openWindow()" :title="t('top.outputTitle')">{{ t('top.output') }}</button>
        <button class="icon" @click="emit('settings')" :title="t('settings.title')"><Settings :size="16" /></button>
      </div>
    </div>
  </header>
</template>

<style scoped>
.topbar {
  display: flex;
  align-items: stretch;
  gap: 14px;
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
  background: var(--go);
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
.standby {
  min-width: 260px;
  max-width: 420px;
  flex: 1;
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
  display: flex;
  gap: 12px;
  align-items: center;
}
.bus {
  display: flex;
  flex-direction: column;
  justify-content: center;
  gap: 3px;
  width: 150px;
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
}
.file {
  display: flex;
  flex-direction: column;
  gap: 6px;
  justify-content: center;
}
.show-name {
  font-weight: 600;
}
</style>
