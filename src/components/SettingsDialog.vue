<script setup lang="ts">
import { computed, ref } from 'vue'
import { useShowStore } from '../stores/show'
import { TRANSITION_MODES, transitionLabel } from '../stores/transport'
import { audioEngine } from '../engine/audioEngine'
import { videoBridge } from '../engine/videoBridge'
import { isTauri } from '../platform'
import { t, localePref, systemLocale } from '../i18n'
import TimeInput from './TimeInput.vue'
import DevicePicker from './DevicePicker.vue'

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
        <label>{{ t('settings.cartColumns') }}</label>
        <input type="number" min="2" max="8" v-model.number="s.cartColumns" style="width: 90px" />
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
