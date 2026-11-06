<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import { useShowStore } from '../stores/show'
import { TRANSITION_MODES, transitionLabel } from '../stores/transport'
import { audioEngine } from '../engine/audioEngine'
import { videoBridge } from '../engine/videoBridge'
import { isTauri } from '../platform'
import { t, localePref, systemLocale } from '../i18n'
import TimeInput from './TimeInput.vue'
import DevicePicker from './DevicePicker.vue'
import { oscStatus } from '../engine/oscControl'
import { midiState, learnMidi, applyLearned, cancelLearn, describeMidi } from '../engine/midi'
import type { MidiTrigger } from '../types'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()
const s = computed(() => show.show.settings)
const supportsSink = audioEngine().supportsDeviceSelection
const systemLangName = computed(() => (systemLocale() === 'it' ? 'Italiano' : 'English'))

const bridge = videoBridge()
const obsUrl = ref(bridge.obsUrl)
const obsConnected = ref(bridge.ready.obs)
bridge.onStatus = () => {
  obsUrl.value = bridge.obsUrl
  obsConnected.value = bridge.ready.obs
}
const copied = ref(false)
async function copyObsUrl() {
  await navigator.clipboard.writeText(obsUrl.value)
  copied.value = true
  setTimeout(() => (copied.value = false), 1500)
}
const osc = ref<Awaited<ReturnType<typeof oscStatus>>>(null)
async function refreshOsc() {
  osc.value = await oscStatus()
}
refreshOsc()
const oscTimer = setInterval(refreshOsc, 1500)
onBeforeUnmount(() => {
  clearInterval(oscTimer)
  cancelLearn()
})

const learningKey = ref<string | null>(null)
async function learn(key: 'go' | 'stop' | 'pause') {
  if (learningKey.value) {
    cancelLearn()
    learningKey.value = null
    return
  }
  learningKey.value = key
  const m = await learnMidi()
  applyLearned(s.value.midi[key], m)
  learningKey.value = null
}
function describe(tr: MidiTrigger) {
  return tr.enabled ? describeMidi({ kind: tr.kind, channel: tr.channel, data1: tr.data1, data2: tr.data2 }) : '—'
}

function identify() {
  bridge.post({ t: 'identify', text: show.show.name })
}
</script>

<template>
  <div class="modal-bg" @mousedown.self="emit('close')">
    <div class="modal">
      <div class="head">
        <h3>{{ t('settings.title') }}</h3>
        <label class="lang">
          <span class="muted">{{ t('settings.language') }}</span>
          <select v-model="localePref">
            <option value="auto">{{ t('settings.languageAuto', { lang: systemLangName }) }}</option>
            <option value="it">Italiano</option>
            <option value="en">English</option>
          </select>
        </label>
      </div>

      <h4>{{ t('settings.outputs') }}</h4>
      <div class="form">
        <label>{{ t('bus.queue') }}</label>
        <div class="col">
          <DevicePicker v-if="supportsSink" v-model="s.buses.queue.deviceId" />
          <span class="muted small">{{ t('settings.queueHint') }}</span>
        </div>
        <label>{{ t('bus.cart') }}</label>
        <div class="col">
          <DevicePicker v-if="supportsSink" v-model="s.buses.cart.deviceId" />
          <span class="muted small">{{ t('settings.cartHint') }}</span>
        </div>
        <template v-if="!supportsSink">
          <label></label>
          <span class="muted small">{{ t('settings.noSink') }}</span>
        </template>
      </div>

      <h4>{{ t('bus.queue') }}</h4>
      <div class="form">
        <label>{{ t('insp.transition') }}</label>
        <div class="col">
          <div class="row">
            <select v-model="s.transition">
              <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
            </select>
            <template v-if="s.transition === 'crossfade' || s.transition === 'fadeout'">
              <span class="muted">{{ t('settings.duration') }}</span>
              <TimeInput v-model="s.transitionTime" />
            </template>
          </div>
          <span class="muted small">{{ t('settings.transitionHint') }}</span>
        </div>
        <label>{{ t('settings.afterPlay') }}</label>
        <label class="check"><input type="checkbox" v-model="s.autoRemovePlayed" /> {{ t('settings.autoRemove') }}</label>
        <label>{{ t('settings.panicFade') }}</label>
        <div class="col"><TimeInput v-model="s.panicFade" /><span class="muted small">{{ t('settings.panicHint') }}</span></div>
        <label>{{ t('settings.goLock') }}</label>
        <div class="row"><input type="number" min="0" max="2000" step="50" v-model.number="s.goLockMs" style="width: 90px" /> ms</div>
      </div>

      <h4>{{ t('settings.control') }}</h4>
      <div class="form">
        <label>OSC</label>
        <div class="col">
          <div class="row">
            <label class="check"><input type="checkbox" v-model="s.osc.enabled" :disabled="!isTauri" /> {{ t('settings.oscEnable') }}</label>
            <span class="muted">{{ t('settings.port') }}</span>
            <input type="number" min="1024" max="65535" v-model.lazy.number="s.osc.port" style="width: 90px" :disabled="!isTauri" />
          </div>
          <div class="row">
            <span class="muted">{{ t('settings.passcode') }}</span>
            <input v-model.lazy.trim="s.osc.passcode" style="width: 120px" :placeholder="t('settings.noPasscode')" />
            <template v-if="osc">
              <span class="dot" :class="{ on: osc.running }"></span>
              <span class="small" :class="osc.running ? 'ok' : 'muted'">{{ osc.running ? t('settings.oscRunning', { tcp: osc.tcp_clients, subs: osc.subscribers }) : t('settings.oscOff') }}</span>
            </template>
          </div>
          <span class="muted small">{{ isTauri ? t('settings.oscHint') : t('settings.desktopOnly') }}</span>
        </div>
        <label>MIDI</label>
        <div class="col">
          <div class="row">
            <label class="check"><input type="checkbox" v-model="s.midi.enabled" :disabled="!midiState.supported" /> {{ t('settings.midiEnable') }}</label>
            <select v-model="s.midi.inputId" :disabled="!s.midi.enabled">
              <option value="">{{ t('settings.midiAllInputs') }}</option>
              <option v-for="i in midiState.inputs" :key="i.id" :value="i.id">{{ i.name }}</option>
            </select>
          </div>
          <span class="muted small">
            {{ !midiState.supported ? t('settings.midiUnsupported') : midiState.error ? midiState.error : t('settings.midiInputs', { n: midiState.inputs.length }) }}
            <template v-if="midiState.last"> · {{ t('settings.midiLast') }}: <span class="mono">{{ midiState.last }}</span></template>
          </span>
          <div v-if="s.midi.enabled" class="midi-ws">
            <template v-for="k in (['go', 'stop', 'pause'] as const)" :key="k">
              <span>{{ t(`settings.midi.${k}`) }}</span>
              <span class="mono small">{{ describe(s.midi[k]) }}</span>
              <button class="small-btn" @click="learn(k)">{{ learningKey === k ? t('trig.midiListening') : t('trig.midiLearn') }}</button>
              <button class="small-btn" :disabled="!s.midi[k].enabled" @click="s.midi[k].enabled = false">×</button>
            </template>
          </div>
        </div>
      </div>

      <h4>{{ t('cueType.video') }}</h4>
      <div class="form">
        <label>{{ t('settings.obsSource') }}</label>
        <div class="col">
          <div v-if="obsUrl" class="row">
            <code class="url">{{ obsUrl }}</code>
            <button class="small-btn" @click="copyObsUrl">{{ copied ? t('settings.copied') : t('settings.copy') }}</button>
            <span class="dot" :class="{ on: obsConnected }"></span>
            <span class="small" :class="obsConnected ? 'ok' : 'muted'">{{ obsConnected ? t('settings.connected') : t('settings.notConnected') }}</span>
          </div>
          <span v-else class="muted small">{{ t('settings.desktopOnly') }}</span>
          <span class="muted small">{{ t('settings.obsHint') }}</span>
        </div>
        <label>{{ t('settings.screens') }}</label>
        <button class="small-btn" @click="identify">{{ t('settings.identify') }}</button>
      </div>
      <p class="muted small">
        {{ isTauri ? t('settings.footerDesktop') : t('settings.footerBrowser') }}
        {{ t('settings.footerSaved') }}
      </p>
      <div class="actions"><button class="primary" @click="emit('close')">{{ t('common.close') }}</button></div>
    </div>
  </div>
</template>

<style scoped>
.modal-bg {
  position: fixed;
  inset: 0;
  background: rgba(0, 0, 0, 0.55);
  display: grid;
  place-items: center;
  z-index: 50;
}
.modal {
  width: 600px;
  max-width: calc(100vw - 32px);
  max-height: calc(100vh - 32px);
  overflow-y: auto;
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 10px;
  padding: 16px;
}
h3 {
  margin: 0;
  font-size: 15px;
}
.head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
  margin-bottom: 4px;
}
.lang {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
}
h4 {
  margin: 14px 0 8px;
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
  border-top: 1px solid var(--line);
  padding-top: 10px;
}
.check {
  display: flex;
  align-items: center;
  gap: 6px;
  padding-top: 5px;
}
.url {
  font-family: var(--mono);
  font-size: 12px;
  background: var(--bg);
  border: 1px solid var(--line);
  border-radius: 4px;
  padding: 3px 6px;
  user-select: all;
}
.midi-ws {
  display: grid;
  grid-template-columns: auto 1fr auto auto;
  gap: 4px 8px;
  align-items: center;
  width: 100%;
  margin-top: 4px;
}
.dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-3);
}
.dot.on {
  background: var(--go);
}
.ok {
  color: var(--go);
}
.form {
  display: grid;
  grid-template-columns: 140px 1fr;
  gap: 10px 12px;
  align-items: start;
}
.form > label {
  color: var(--text-2);
  padding-top: 6px;
}
.col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  align-items: flex-start;
}
.row {
  display: flex;
  gap: 6px;
  align-items: center;
}
.small {
  font-size: 11px;
}
.form > button {
  justify-self: start;
}
.small-btn {
  font-size: 12px;
  padding: 3px 8px;
}
.actions {
  display: flex;
  justify-content: flex-end;
  margin-top: 12px;
}
</style>
