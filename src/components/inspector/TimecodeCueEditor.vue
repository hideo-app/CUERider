<script setup lang="ts">
// Timecode cue: MTC on a MIDI output or LTC on a bus, from a start time, at a rate.
import { computed, onMounted } from 'vue'
import { TC_RATES, formatTc, parseTc } from '../../engine/timecode'
import type { TimecodeCue } from '../../types'
import { useShowStore } from '../../stores/show'
import { getMidiAccess, midiState } from '../../engine/midi'
import { nativeAudio } from '../../engine/nativeAudio'
import { formatDb } from '../../utils/format'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'
import BusSelect from '../BusSelect.vue'

const props = defineProps<{ cue: TimecodeCue }>()
const show = useShowStore()

onMounted(() => getMidiAccess().catch(() => {}))

const defaultName = computed(() => {
  const id = show.show.settings.midi.outputId
  const port = id ? midiState.outputs.find((o) => o.id === id) : midiState.outputs[0]
  return port ? t('midiOut.default', { name: port.name }) : t('midiOut.defaultNone')
})
const missing = computed(() => !!props.cue.outputId && midiState.ready && !midiState.outputs.some((o) => o.id === props.cue.outputId))

/** the start time, as typed; written back normalised when it is valid */
const startValid = computed(() => parseTc(props.cue.start, props.cue.fps) !== null)
function commitStart(e: Event) {
  const tc = parseTc((e.target as HTMLInputElement).value, props.cue.fps)
  if (tc) props.cue.start = formatTc(tc, props.cue.fps).replace(';', ':')
}
const rateLabel = (r: number) => (r === 29.97 ? t('tc.rateDf') : `${r} fps`)
</script>

<template>
  <div class="insp-grid">
    <label>{{ t('tc.mode') }}</label>
    <select v-model="cue.mode">
      <option value="mtc">{{ t('tc.mtc') }}</option>
      <option value="ltc" :disabled="!nativeAudio().available">{{ t('tc.ltc') }}</option>
    </select>
    <label>{{ t('tc.start') }}</label>
    <div class="inline">
      <input class="mono tc" :class="{ bad: !startValid }" :value="cue.start" placeholder="01:00:00:00" spellcheck="false" @change="commitStart" />
      <span v-if="!startValid" class="warn small">{{ t('tc.invalid') }}</span>
    </div>
    <label>{{ t('tc.rate') }}</label>
    <select v-model.number="cue.fps">
      <option v-for="r in TC_RATES" :key="r" :value="r">{{ rateLabel(r) }}</option>
    </select>
    <label>{{ t('insp.duration') }}</label>
    <div class="inline">
      <TimeInput v-model="cue.duration" />
      <span class="muted small">{{ t('tc.durationHint') }}</span>
    </div>
    <template v-if="cue.mode === 'mtc'">
      <label>{{ t('midiOut.output') }}</label>
      <select v-model="cue.outputId">
        <option value="">{{ defaultName }}</option>
        <option v-for="o in midiState.outputs" :key="o.id" :value="o.id">{{ o.name }}</option>
        <option v-if="missing" :value="cue.outputId">{{ t('midiOut.portMissing') }}</option>
      </select>
    </template>
    <template v-else>
      <label>{{ t('insp.output') }}</label>
      <BusSelect v-model="cue.bus" :auto-label="t('insp.outputAuto')" />
      <label>{{ t('tc.level') }}</label>
      <div class="slider">
        <input type="range" min="-40" max="0" step="0.5" v-model.number="cue.level" @dblclick="cue.level = -12" />
        <span class="val">{{ formatDb(cue.level) }}</span>
      </div>
    </template>
  </div>
  <p class="muted small">{{ cue.mode === 'mtc' ? t('tc.mtcHint') : t('tc.ltcHint') }}</p>
</template>

<style scoped>
.tc {
  width: 120px;
}
.tc.bad {
  border-color: var(--stop);
}
</style>
