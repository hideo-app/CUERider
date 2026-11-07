<script setup lang="ts">
// MIDI cue: output, message, channel / values, hold (release on stop).
import { computed, onMounted } from 'vue'
import type { MidiOutCue } from '../../types'
import { useShowStore } from '../../stores/show'
import { canHold, getMidiAccess, midiCueBytes, midiState, MSC_COMMANDS, MSC_FORMATS, parseSysex, sendMidiBytes } from '../../engine/midi'
import { parseMidiFile } from '../../engine/midiFile'
import { isTauri, mediaUrl, pathToPicked, fileToPicked } from '../../platform'
import { formatTime } from '../../utils/format'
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

const sysexOk = computed(() => parseSysex(props.cue.sysex) !== null)
const channelKind = computed(() => ['noteOn', 'noteOff', 'cc', 'pc'].includes(props.cue.kind))

/** a .mid file for the cue; its length is read at once */
async function pickFile() {
  let picked: { file: string; name: string } | null = null
  if (isTauri) {
    const { open } = await import('@tauri-apps/plugin-dialog')
    const res = await open({ multiple: false, filters: [{ name: 'MIDI', extensions: ['mid', 'midi', 'smf'] }] })
    if (typeof res === 'string') picked = pathToPicked(res)
  } else {
    const input = document.createElement('input')
    input.type = 'file'
    input.accept = '.mid,.midi,.smf'
    const f = await new Promise<File | undefined>((resolve) => {
      input.onchange = () => resolve(input.files?.[0])
      input.click()
    })
    if (f) picked = fileToPicked(f)
  }
  if (!picked) return
  props.cue.file = picked.file
  props.cue.fileName = picked.name
  if (!props.cue.name || props.cue.name === 'MIDI') props.cue.name = picked.name.replace(/\.[^.]+$/, '')
  try {
    const buf = await fetch(mediaUrl(picked.file)).then((r) => r.arrayBuffer())
    props.cue.fileDuration = parseMidiFile(buf).duration
  } catch (e) {
    props.cue.fileDuration = 0
    show.lastError = String((e as Error).message ?? e)
  }
}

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
        <option v-if="missing" :value="cue.outputId">{{ t('midiOut.portMissing') }}</option>
      </select>
    </div>
    <label>{{ t('midiOut.message') }}</label>
    <select v-model="cue.kind">
      <option value="noteOn">Note On</option>
      <option value="noteOff">Note Off</option>
      <option value="cc">Control Change</option>
      <option value="pc">Program Change</option>
      <option value="msc">MIDI Show Control</option>
      <option value="sysex">SysEx</option>
      <option value="file">{{ t('midiOut.file') }}</option>
    </select>
    <template v-if="channelKind">
      <label>{{ t('midiOut.channel') }}</label>
      <input type="number" min="1" max="16" v-model.number="cue.channel" style="width: 70px" />
      <label>{{ data1Label }}</label>
      <input type="number" min="0" max="127" v-model.number="cue.data1" style="width: 70px" />
      <template v-if="cue.kind !== 'pc'">
        <label>{{ data2Label }}</label>
        <input type="number" min="0" max="127" v-model.number="cue.data2" style="width: 70px" />
      </template>
    </template>
    <template v-else-if="cue.kind === 'msc'">
      <label>{{ t('midiOut.mscDevice') }}</label>
      <div class="inline">
        <input type="number" min="0" max="127" v-model.number="cue.msc.device" style="width: 70px" />
        <span class="muted small">{{ t('midiOut.mscDeviceHint') }}</span>
      </div>
      <label>{{ t('midiOut.mscFormat') }}</label>
      <select v-model.number="cue.msc.format">
        <option v-for="[n, name] in MSC_FORMATS" :key="n" :value="n">{{ name }} ({{ n.toString(16).padStart(2, '0').toUpperCase() }})</option>
      </select>
      <label>{{ t('midiOut.mscCommand') }}</label>
      <select v-model.number="cue.msc.command">
        <option v-for="[n, name] in MSC_COMMANDS" :key="n" :value="n">{{ name }}</option>
      </select>
      <label>{{ t('midiOut.mscQ') }}</label>
      <input class="mono" v-model.trim="cue.msc.q" placeholder="1.5" style="width: 120px" />
      <label>{{ t('midiOut.mscList') }}</label>
      <input class="mono" v-model.trim="cue.msc.list" style="width: 120px" />
      <label>{{ t('midiOut.mscPath') }}</label>
      <input class="mono" v-model.trim="cue.msc.path" style="width: 120px" />
      <label></label>
      <span class="mono small muted">{{ midiCueBytes(cue).map((b) => b.toString(16).padStart(2, '0').toUpperCase()).join(' ') }}</span>
    </template>
    <template v-else-if="cue.kind === 'sysex'">
      <label>{{ t('midiOut.sysex') }}</label>
      <input class="mono" :class="{ bad: !sysexOk }" v-model="cue.sysex" placeholder="F0 7D 01 02 F7" spellcheck="false" />
      <label></label>
      <span class="muted small" :class="{ warn: !sysexOk }">{{ sysexOk ? t('midiOut.sysexHint') : t('midiOut.sysexBad') }}</span>
    </template>
    <template v-else-if="cue.kind === 'file'">
      <label>{{ t('midiOut.file') }}</label>
      <div class="inline">
        <span class="file-name" :title="cue.file">{{ cue.fileName || t('insp.noFile') }}</span>
        <button @click="pickFile">{{ t('common.choose') }}</button>
      </div>
      <label></label>
      <span class="muted small">{{ cue.fileDuration ? formatTime(cue.fileDuration) + ' · ' : '' }}{{ t('midiOut.fileHint') }}</span>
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
      <button v-if="cue.kind !== 'file'" :disabled="cue.kind === 'sysex' && !sysexOk" @click="sendNow">{{ t('midiOut.send') }}</button>
      <span v-if="midiState.error" class="warn">{{ midiState.error }}</span>
      <span v-else-if="midiState.ready" class="muted small">{{ t('midiOut.outputs', { n: midiState.outputs.length }) }}</span>
    </div>
  </div>
  <p class="muted small">{{ t('midiOut.hint') }}</p>
</template>
