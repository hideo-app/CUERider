<script setup lang="ts">
// Mic cue: an audio input on a bus while it runs — input, bus, level, pan, fades, matrix.
import { computed } from 'vue'
import { patchOf, isBusId, CART_BUS, QUEUE_BUS, type Crosspoints, type MicCue } from '../../types'
import { useShowStore } from '../../stores/show'
import { nativeAudio } from '../../engine/nativeAudio'
import { cueMatrix, isDefaultRouting } from '../../model/matrix'
import { formatDb, gainToDb } from '../../utils/format'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'
import BusSelect from '../BusSelect.vue'
import MatrixEditor from '../MatrixEditor.vue'

const props = defineProps<{ cue: MicCue }>()
const show = useShowStore()
const native = nativeAudio()

const input = computed(() => show.show.settings.inputs.find((i) => i.id === props.cue.input))
const status = computed(() => native.inputs.status.find((s) => s.id === props.cue.input))
/** the input's level now (dB), for the meter */
const levelDb = computed(() => gainToDb(native.inputs.peaks[props.cue.input] ?? 0))

/** the bus it plays on, and its patch's outputs */
const outputs = computed(() => {
  const s = show.show.settings
  const list = show.listOfCue(props.cue.id)
  const bus = props.cue.bus !== 'auto' && isBusId(props.cue.bus, s) ? props.cue.bus : list && isBusId(list.bus, s) ? list.bus : list?.kind === 'cart' ? CART_BUS : QUEUE_BUS
  return patchOf(s, bus)?.outputs ?? 2
})
const routing = computed(() => ({ fileChannels: input.value?.channels.length ?? 1, matrix: props.cue.matrix, outLevels: props.cue.outLevels }))
const rowLabels = computed(() => (input.value?.channels ?? [0]).map((c) => t('input.ch', { n: c + 1 })))
const colLabels = computed(() => Array.from({ length: outputs.value }, (_, i) => String(i + 1)))
const shownMatrix = computed(() => cueMatrix(routing.value, outputs.value))
const shownLevels = computed(() => colLabels.value.map((_, i) => props.cue.outLevels[i] ?? 0))
function setMatrix(m: Crosspoints) {
  props.cue.matrix = m
}
function setLevels(l: number[]) {
  props.cue.outLevels = l
}
function resetMatrix() {
  props.cue.matrix = []
  props.cue.outLevels = []
}
</script>

<template>
  <div class="insp-grid">
    <label>{{ t('mic.input') }}</label>
    <div class="col">
      <select v-model="cue.input">
        <option value="">{{ t('mic.noInput') }}</option>
        <option v-for="i in show.show.settings.inputs" :key="i.id" :value="i.id">{{ show.inputName(i.id) }}</option>
      </select>
      <div v-if="input" class="meter-row">
        <span class="meter" role="meter" :aria-valuenow="Math.round(levelDb)" aria-valuemin="-60" aria-valuemax="0" :aria-label="t('mic.level')">
          <span class="fill" :style="{ width: `${Math.max(0, Math.min(100, ((levelDb + 60) / 60) * 100))}%` }"></span>
        </span>
        <span class="muted small">
          <template v-if="status && !status.ok">{{ status.error || t('input.closed') }}</template>
          <template v-else-if="status?.name">{{ status.name }}</template>
        </span>
      </div>
      <span v-if="!show.show.settings.inputs.length" class="muted small">{{ t('mic.noInputsHint') }}</span>
    </div>
    <label>{{ t('insp.output') }}</label>
    <BusSelect v-model="cue.bus" :auto-label="t('insp.outputAuto')" />
    <label>{{ t('insp.volume') }}</label>
    <div class="slider">
      <input type="range" min="-60" max="12" step="0.5" v-model.number="cue.volume" @dblclick="cue.volume = 0" />
      <span class="val">{{ formatDb(cue.volume) }}</span>
    </div>
    <template v-if="outputs === 2">
      <label>{{ t('insp.pan') }}</label>
      <div class="slider">
        <input type="range" min="-1" max="1" step="0.05" v-model.number="cue.pan" @dblclick="cue.pan = 0" />
        <span class="val">{{ cue.pan === 0 ? 'C' : cue.pan < 0 ? `L${Math.round(-cue.pan * 100)}` : `R${Math.round(cue.pan * 100)}` }}</span>
      </div>
    </template>
    <label>Fade in</label>
    <TimeInput v-model="cue.fadeIn" />
    <label>Fade out</label>
    <TimeInput v-model="cue.fadeOut" />
    <label>{{ t('insp.duration') }}</label>
    <div class="inline">
      <TimeInput v-model="cue.duration" />
      <span class="muted small">{{ t('tc.durationHint') }}</span>
    </div>
    <template v-if="input">
      <label>{{ t('matrix.title') }}</label>
      <div class="col">
        <MatrixEditor
          :model-value="shownMatrix"
          :levels="shownLevels"
          :row-labels="rowLabels"
          :col-labels="colLabels"
          :corner="t('matrix.corner')"
          @update:model-value="setMatrix"
          @update:levels="setLevels"
          :gangs="cue.outGangs ?? []"
          @update:gangs="cue.outGangs = $event"
        />
        <button v-if="!isDefaultRouting(cue)" type="button" class="reset" @click="resetMatrix">{{ t('matrix.reset') }}</button>
      </div>
    </template>
  </div>
  <p class="muted small">{{ native.available ? t('mic.hint') : t('err.micDesktop') }}</p>
</template>

<style scoped>
.col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.meter-row {
  display: flex;
  align-items: center;
  gap: 8px;
}
.meter {
  position: relative;
  width: 140px;
  height: 6px;
  border-radius: 3px;
  background: var(--bg-2);
  overflow: hidden;
}
.meter .fill {
  position: absolute;
  inset: 0 auto 0 0;
  background: var(--go);
}
.reset {
  align-self: flex-start;
}
</style>
