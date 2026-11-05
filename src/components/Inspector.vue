<script setup lang="ts">
import { computed } from 'vue'
import { useShowStore, CUE_COLORS, cueTypeLabel } from '../stores/show'
import { useTransportStore, TRANSITION_MODES, transitionLabel } from '../stores/transport'
import { isMediaCue, type MediaCue } from '../types'
import { formatTime, SILENCE_DB } from '../utils/format'
import { pickMediaFiles } from '../platform'
import { t } from '../i18n'
import TimeInput from './TimeInput.vue'
import HotkeyInput from './HotkeyInput.vue'

const show = useShowStore()
const transport = useTransportStore()
const cue = computed(() => show.selected)
const media = computed<MediaCue | null>(() => (cue.value && isMediaCue(cue.value) ? cue.value : null))

const effectiveTransition = computed(() =>
  media.value && media.value.transition !== 'default' ? media.value.transition : show.show.settings.transition,
)

const targets = computed(() => show.cues.filter((c) => c.id !== cue.value?.id && (isMediaCue(c) || c.type === 'wait')))

const effectiveLength = computed(() => {
  const m = media.value
  if (!m) return 0
  const end = m.endAt > 0 ? m.endAt : m.fileDuration
  return Math.max(0, end - m.startAt)
})

async function replaceFile() {
  const m = media.value
  if (!m) return
  const [f] = await pickMediaFiles(m.type, false)
  if (f) show.setCueFile(m, f)
}

const isRunning = computed(() => (cue.value ? transport.runningByRef.has(cue.value.id) : false))
function audition() {
  if (!cue.value) return
  if (isRunning.value) transport.stopRef(cue.value.id, 0.3)
  else transport.preview(cue.value)
}

function dbLabel(v: number) {
  return v <= SILENCE_DB ? '-∞ dB' : `${v > 0 ? '+' : ''}${v.toFixed(1)} dB`
}
</script>

<template>
  <aside class="panel inspector">
    <div class="panel-head">
      <span>{{ t('insp.title') }}</span>
      <div class="spacer"></div>
      <template v-if="cue">
        <span class="type-pill">{{ cueTypeLabel(cue.type) }}</span>
        <button v-if="cue.type !== 'memo'" class="icon" :class="{ stop: isRunning }" @click="audition" :title="isRunning ? t('insp.stop') : t('insp.auditionTitle')">
          {{ isRunning ? '■ ' + t('insp.stop') : '▶ ' + t('insp.audition') }}
        </button>
      </template>
    </div>

    <div v-if="!cue" class="empty muted">
      {{ show.selectedIds.length > 1 ? t('insp.multiSelected', { n: show.selectedIds.length }) : t('insp.selectCue') }}
    </div>

    <div v-else class="body">
      <div class="grid">
        <label>{{ t('insp.number') }}</label>
        <input class="mono" v-model="cue.number" style="width: 80px" />
        <label>{{ t('insp.name') }}</label>
        <input v-model="cue.name" />
        <label>{{ t('insp.color') }}</label>
        <div class="colors">
          <button
            v-for="col in CUE_COLORS"
            :key="col"
            class="swatch"
            :class="{ on: cue.color === col }"
            :style="{ background: col || 'var(--bg)' }"
            :title="col || t('common.none')"
            @click="cue.color = col"
          ></button>
        </div>
        <label>{{ t('insp.hotkey') }}</label>
        <HotkeyInput v-model="cue.hotkey" />
        <label>{{ t('insp.preWait') }}</label>
        <TimeInput v-model="cue.preWait" />
        <label>{{ t('insp.continue') }}</label>
        <select v-model="cue.continueMode">
          <option value="none">{{ t('insp.contNone') }}</option>
          <option value="auto-continue">{{ t('insp.contAutoContinue') }}</option>
          <option value="auto-follow">{{ t('insp.contAutoFollow') }}</option>
        </select>
        <label></label>
        <label class="check"><input type="checkbox" v-model="cue.disabled" /> {{ t('insp.disabled') }}</label>
      </div>

      <!-- MEDIA -->
      <template v-if="media">
        <h4>{{ cueTypeLabel(media.type) }}</h4>
        <div class="file-row">
          <div class="file-name" :title="media.file">{{ media.fileName || t('insp.noFile') }}</div>
          <button @click="replaceFile">{{ t('common.choose') }}</button>
        </div>
        <div class="muted small" v-if="media.fileDuration">
          {{ t('insp.fileDuration') }} <span class="mono">{{ formatTime(media.fileDuration) }}</span> · {{ t('insp.inUse') }}
          <span class="mono">{{ formatTime(effectiveLength) }}</span>
        </div>
        <div class="grid">
          <label>{{ t('insp.volume') }}</label>
          <div class="slider">
            <input type="range" min="-60" max="12" step="0.5" v-model.number="media.volume" @dblclick="media.volume = 0" />
            <span class="mono">{{ dbLabel(media.volume) }}</span>
          </div>
          <label>{{ t('insp.pan') }}</label>
          <div class="slider">
            <input type="range" min="-1" max="1" step="0.05" v-model.number="media.pan" @dblclick="media.pan = 0" />
            <span class="mono">{{ media.pan === 0 ? 'C' : media.pan < 0 ? `L${Math.round(-media.pan * 100)}` : `R${Math.round(media.pan * 100)}` }}</span>
          </div>
          <label>{{ t('insp.start') }}</label>
          <TimeInput v-model="media.startAt" />
          <label>{{ t('insp.end') }}</label>
          <div class="inline"><TimeInput v-model="media.endAt" /><span class="muted small">{{ t('insp.endHint') }}</span></div>
          <label>Fade in</label>
          <TimeInput v-model="media.fadeIn" />
          <label>Fade out</label>
          <TimeInput v-model="media.fadeOut" />
          <label></label>
          <label class="check"><input type="checkbox" v-model="media.loop" /> {{ t('insp.loop') }}</label>
          <label>{{ t('insp.transition') }}</label>
          <div class="inline">
            <select v-model="media.transition">
              <option value="default">{{ t('insp.transitionDefault', { mode: transitionLabel(show.show.settings.transition) }) }}</option>
              <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
            </select>
          </div>
          <template v-if="effectiveTransition === 'crossfade' || effectiveTransition === 'fadeout'">
            <label>{{ t('insp.transitionTime') }}</label>
            <div class="inline">
              <TimeInput v-model="media.transitionTime" />
              <span class="muted small">{{ t('insp.transitionTimeHint', { time: formatTime(show.show.settings.transitionTime) }) }}</span>
            </div>
          </template>
          <template v-if="media.type === 'video'">
            <label>{{ t('insp.target') }}</label>
            <select v-model="media.target">
              <option value="window">{{ t('insp.targetWindow') }}</option>
              <option value="obs">{{ t('insp.targetObs') }}</option>
            </select>
            <label>{{ t('insp.fit') }}</label>
            <select v-model="media.fit">
              <option value="contain">{{ t('insp.fitContain') }}</option>
              <option value="cover">{{ t('insp.fitCover') }}</option>
              <option value="fill">{{ t('insp.fitFill') }}</option>
            </select>
            <label></label>
            <label class="check"><input type="checkbox" v-model="media.holdLastFrame" /> {{ t('insp.holdLastFrame') }}</label>
          </template>
        </div>
      </template>

      <!-- FADE -->
      <template v-if="cue.type === 'fade'">
        <h4>{{ cueTypeLabel('fade') }}</h4>
        <div class="grid">
          <label>{{ t('insp.cueTarget') }}</label>
          <select v-model="cue.targetId">
            <option value="">{{ t('insp.chooseTarget') }}</option>
            <option v-for="tg in targets" :key="tg.id" :value="tg.id">{{ tg.number }} · {{ tg.name }}</option>
          </select>
          <label>{{ t('insp.duration') }}</label>
          <TimeInput v-model="cue.duration" />
          <label>{{ t('insp.finalLevel') }}</label>
          <div class="slider">
            <input type="range" min="-60" max="12" step="0.5" v-model.number="cue.targetVolume" />
            <span class="mono">{{ dbLabel(cue.targetVolume) }}</span>
          </div>
          <label></label>
          <label class="check"><input type="checkbox" v-model="cue.stopWhenDone" /> {{ t('insp.stopWhenDone') }}</label>
        </div>
      </template>

      <!-- STOP -->
      <template v-if="cue.type === 'stop'">
        <h4>{{ cueTypeLabel('stop') }}</h4>
        <div class="grid">
          <label>{{ t('insp.cueTarget') }}</label>
          <select v-model="cue.targetId">
            <option value="">{{ t('insp.stopEverything') }}</option>
            <option v-for="tg in targets" :key="tg.id" :value="tg.id">{{ tg.number }} · {{ tg.name }}</option>
          </select>
          <label>Fade out</label>
          <TimeInput v-model="cue.fadeTime" />
        </div>
      </template>

      <!-- WAIT -->
      <template v-if="cue.type === 'wait'">
        <h4>{{ cueTypeLabel('wait') }}</h4>
        <div class="grid">
          <label>{{ t('insp.duration') }}</label>
          <TimeInput v-model="cue.duration" />
        </div>
      </template>

      <h4>{{ t('insp.notes') }}</h4>
      <textarea v-model="cue.notes" rows="3" :placeholder="t('insp.notesPlaceholder')"></textarea>
    </div>
  </aside>
</template>

<style scoped>
.inspector {
  width: 380px;
  flex-shrink: 0;
}
.body {
  padding: 10px 12px 16px;
  overflow: auto;
  display: flex;
  flex-direction: column;
  gap: 8px;
}
.empty {
  padding: 30px;
  text-align: center;
}
.grid {
  display: grid;
  grid-template-columns: 96px 1fr;
  gap: 7px 10px;
  align-items: center;
}
.grid > label:not(.check) {
  color: var(--text-2);
  font-size: 12px;
}
.check {
  display: flex;
  align-items: center;
  gap: 6px;
}
h4 {
  margin: 10px 0 2px;
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
  border-top: 1px solid var(--line);
  padding-top: 10px;
}
.colors {
  display: flex;
  gap: 4px;
  flex-wrap: wrap;
}
.swatch {
  width: 20px;
  height: 20px;
  padding: 0;
  border-radius: 4px;
}
.swatch.on {
  outline: 2px solid #fff;
  outline-offset: 1px;
}
.slider {
  display: flex;
  align-items: center;
  gap: 8px;
}
.slider input {
  flex: 1;
}
.slider span {
  width: 62px;
  text-align: right;
  font-size: 12px;
}
.inline {
  display: flex;
  align-items: center;
  gap: 8px;
}
.file-row {
  display: flex;
  gap: 8px;
  align-items: center;
}
.file-name {
  flex: 1;
  padding: 5px 8px;
  border-radius: var(--radius);
  background: var(--bg);
  border: 1px solid var(--line);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.small {
  font-size: 11px;
}
.type-pill {
  background: var(--bg-4);
  padding: 2px 8px;
  border-radius: 10px;
  text-transform: none;
  letter-spacing: 0;
  color: var(--text);
}
button.stop {
  background: #3a1d20;
  border-color: #6b2a2e;
}
</style>
