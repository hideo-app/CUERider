<script setup lang="ts">
// MIDI cue: output, message, channel / values, hold (release on stop).
import { computed, onMounted } from 'vue'
import type { MidiOutCue } from '../../types'
import { useShowStore } from '../../stores/show'
import { canHold, getMidiAccess, midiCueBytes, midiState, sendMidiBytes } from '../../engine/midi'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'

const props = defineProps<{ cue: MidiOutCue }>()
const show = useShowStore()

onMounted(() => getMidiAccess().catch(() => {}))

const defaultName = computed(() => {
  const id = show.show.settings.midi.outputId
  const port = id ? midiState.outputs.find((o) => o.id === id) : midiState.outputs[0]
  return port ? t('midiOut.default', { name: port.name }) : t('midiOut.defaultNone')
})
/** a port chosen for this cue that is not connected now */
const missing = computed(() => !!props.cue.outputId && midiState.ready && !midiState.outputs.some((o) => o.id === props.cue.outputId))

const data1Label = computed(() => (props.cue.kind === 'cc' ? t('midiOut.controller') : props.cue.kind === 'pc' ? t('midiOut.program') : t('midiOut.note')))
const data2Label = computed(() => (props.cue.kind === 'cc' ? t('midiOut.value') : t('midiOut.velocity')))

/** "Send now": the message, and for a Note On its Note Off half a second later (no stuck notes) */
async function sendNow() {
  const out = props.cue.outputId || show.show.settings.midi.outputId
  try {
    await sendMidiBytes(out, midiCueBytes(props.cue))
    if (props.cue.kind === 'noteOn') setTimeout(() => sendMidiBytes(out, midiCueBytes(props.cue, true)).catch(() => {}), 500)
  } catch (e) {
    show.lastError = String((e as Error).message ?? e)
  }
}
</script>

<template>
  <div class="insp-grid">
    <label>{{ t('midiOut.output') }}</label>
    <div class="inline">
      <select v-model="cue.outputId">
        <option value="">{{ defaultName }}</option>
        <option v-for="o in midiState.outputs" :key="o.id" :value="o.id">{{ o.name }}</option>
        <option v-if="missing" :value="cue.outputId">⚠ {{ t('midiOut.portMissing') }}</option>
      </select>
    </div>
    <label>{{ t('midiOut.message') }}</label>
    <select v-model="cue.kind">
      <option value="noteOn">Note On</option>
      <option value="noteOff">Note Off</option>
      <option value="cc">Control Change</option>
      <option value="pc">Program Change</option>
    </select>
    <label>{{ t('midiOut.channel') }}</label>
    <input type="number" min="1" max="16" v-model.number="cue.channel" style="width: 70px" />
    <label>{{ data1Label }}</label>
    <input type="number" min="0" max="127" v-model.number="cue.data1" style="width: 70px" />
    <template v-if="cue.kind !== 'pc'">
      <label>{{ data2Label }}</label>
      <input type="number" min="0" max="127" v-model.number="cue.data2" style="width: 70px" />
    </template>
    <template v-if="canHold(cue.kind)">
      <label></label>
      <label class="check"><input type="checkbox" v-model="cue.hold" /> {{ t('midiOut.hold') }}</label>
      <template v-if="cue.hold">
        <label>{{ t('midiOut.holdFor') }}</label>
        <div class="inline">
          <TimeInput v-model="cue.duration" />
          <span class="muted small">{{ t('midiOut.holdHint') }}</span>
        </div>
      </template>
    </template>
    <label></label>
    <div class="inline">
      <button @click="sendNow">{{ t('midiOut.send') }}</button>
      <span v-if="midiState.error" class="warn">{{ midiState.error }}</span>
      <span v-else-if="midiState.ready" class="muted small">{{ t('midiOut.outputs', { n: midiState.outputs.length }) }}</span>
    </div>
  </div>
  <p class="muted small">{{ t('midiOut.hint') }}</p>
</template>
