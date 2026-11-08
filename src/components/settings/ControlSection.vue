<script setup lang="ts">
// Settings → Control, one protocol per group: remote control, MIDI, timecode in, OSC.
// The remote / OSC statuses are polled while it is open.
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { Copy, Plus, QrCode, RefreshCw, Trash2, X } from 'lucide-vue-next'
import { useShowStore } from '../../stores/show'
import { isTauri } from '../../platform'
import { t } from '../../i18n'
import type { MidiTrigger } from '../../types'
import { oscStatus } from '../../engine/oscControl'
import { addRemoteKey, remoteAddresses, remoteConfig, remoteError, remoteLink, remoteQr, remoteStatus, removeRemoteKey, renewRemoteKey, type RemoteKey, type RemoteStatus } from '../../engine/remoteControl'
import { REMOTE_ROLES } from '../../engine/remoteRoles'
import { midiState, learnMidi, applyLearned, cancelLearn, describeMidi, getMidiAccess, sendMidiBytes } from '../../engine/midi'
import { TC_RATES } from '../../engine/timecode'
import { timecodeState } from '../../engine/timecodeIn'

const show = useShowStore()
// followed: the show can be replaced while the settings are open (open, undo)
const s = computed(() => show.show.settings)

/** "Test": middle C on channel 1 for half a second on the default MIDI output */
async function testMidiOut() {
  const id = s.value.midi.outputId
  try {
    await sendMidiBytes(id, [0x90, 60, 100])
    setTimeout(() => sendMidiBytes(id, [0x80, 60, 0]).catch(() => {}), 500)
    const port = id ? midiState.outputs.find((o) => o.id === id) : midiState.outputs[0]
    show.lastInfo = t('midiOut.testSent', { name: port?.name ?? '' })
  } catch (e) {
    show.lastError = String((e as Error).message ?? e)
  }
}
getMidiAccess().catch(() => {})

const copied = ref('')
const osc = ref<Awaited<ReturnType<typeof oscStatus>>>(null)
async function refreshOsc() {
  osc.value = await oscStatus()
  remote.value = await remoteStatus()
}

// ---------- remote control (kept on this computer, not in the show) ----------
const remote = ref<RemoteStatus | null>(null)
const remoteHosts = ref<string[]>([])
const remoteHost = ref('')
const linkHost = computed(() => remoteHost.value || remoteHosts.value[0] || 'localhost')
const keyLink = (k: RemoteKey) => remoteLink(linkHost.value, remoteConfig.port, k.token)
/** pages connected with a key (by its name: what Rust reports) */
const keyClients = (k: RemoteKey) => remote.value?.clients.filter((c) => c.name === k.name).length ?? 0
const qrKey = ref<string | null>(null)
const qrSvg = ref('')
async function toggleQr(k: RemoteKey) {
  if (qrKey.value === k.id) {
    qrKey.value = null
    return
  }
  qrKey.value = k.id
  qrSvg.value = ''
  try {
    qrSvg.value = await remoteQr(keyLink(k))
  } catch (e) {
    show.lastInfo = String(e)
  }
}
const qrLink = computed(() => {
  const k = remoteConfig.keys.find((x) => x.id === qrKey.value)
  return k ? keyLink(k) : ''
})
async function copyKeyLink(k: RemoteKey) {
  await navigator.clipboard.writeText(keyLink(k))
  copied.value = 'remote:' + k.id
  setTimeout(() => (copied.value = ''), 1500)
}
function addKey() {
  addRemoteKey(t('remote.keyName', { n: remoteConfig.keys.length + 1 }), 'operate')
}
function renewKey(k: RemoteKey) {
  renewRemoteKey(k.id)
  if (qrKey.value === k.id) {
    qrKey.value = null
    void toggleQr(k)
  }
  show.lastInfo = t('remote.renewed', { name: k.name })
}
function removeKey(k: RemoteKey) {
  if (qrKey.value === k.id) qrKey.value = null
  removeRemoteKey(k.id)
}
// OSC / remote statuses while this section is open
let oscTimer: ReturnType<typeof setInterval> | null = null
onMounted(() => {
  void refreshOsc()
  remoteAddresses().then((a) => (remoteHosts.value = a))
  oscTimer = setInterval(refreshOsc, 1500)
})
onBeforeUnmount(() => {
  if (oscTimer) clearInterval(oscTimer)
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
  return tr.enabled ? describeMidi(tr) : '—'
}
</script>

<template>
  <div class="sec">
    <section v-if="isTauri" class="group">
      <h4 class="group-head">{{ t('remote.title') }} <span class="pc-tag">{{ t('settings.thisComputer') }}</span></h4>
      <p class="group-hint">{{ t('remote.hint') }}</p>
      <label class="srow">
        <span class="srow-label">{{ t('settings.on') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="remoteConfig.enabled" /> <span>{{ t('remote.enable') }}</span></span>
      </label>
      <div class="srow">
        <span class="srow-label">{{ t('settings.port') }}</span>
        <div class="srow-control">
          <input class="num-input" type="number" min="1024" max="65535" v-model.lazy.number="remoteConfig.port" :aria-label="t('settings.port')" />
        </div>
      </div>
      <div v-if="remoteHosts.length > 1" class="srow">
        <span class="srow-label">{{ t('remote.addressLabel') }}</span>
        <div class="srow-control">
          <select v-model="remoteHost" :title="t('remote.address')" :aria-label="t('remote.address')">
            <option value="">{{ remoteHosts[0] }}</option>
            <option v-for="h in remoteHosts.slice(1)" :key="h" :value="h">{{ h }}</option>
          </select>
        </div>
      </div>
      <div v-if="remote && remoteConfig.enabled" class="srow">
        <span class="srow-label">{{ t('settings.status') }}</span>
        <div class="srow-control">
          <span class="status"><span class="dot" :class="{ on: remote.running }"></span><span>{{ remote.running ? t('remote.running', { n: remote.clients.length }) : remoteError || t('common.off') }}</span></span>
        </div>
      </div>
      <div v-if="remoteConfig.keys.length" class="srow full">
        <div class="rkeys">
          <span class="th">{{ t('remote.keyCol') }}</span>
          <span class="th">{{ t('remote.roleCol') }}</span>
          <span class="th"></span>
          <span class="th"></span>
          <template v-for="k in remoteConfig.keys" :key="k.id">
            <span class="rkey-name">
              <span class="dot" :class="{ on: keyClients(k) > 0 }" :title="t('remote.connected', { n: keyClients(k) })"></span>
              <input v-model.lazy.trim="k.name" :aria-label="t('remote.keyCol')" />
            </span>
            <select v-model="k.role" :aria-label="t('remote.roleCol')">
              <option v-for="r in REMOTE_ROLES" :key="r" :value="r">{{ t(`remote.role.${r}`) }}</option>
            </select>
            <span class="rkey-actions">
              <button class="small-btn" :aria-pressed="qrKey === k.id" :title="t('remote.qr')" :aria-label="t('remote.qr')" :disabled="!remoteConfig.enabled" @click="toggleQr(k)"><QrCode :size="14" /></button>
              <button class="small-btn" :title="t('remote.copyLink')" :aria-label="t('remote.copyLink')" :disabled="!remoteConfig.enabled" @click="copyKeyLink(k)">
                <Copy :size="14" /><span v-if="copied === 'remote:' + k.id" class="small">{{ t('remote.copied') }}</span>
              </button>
              <button class="small-btn" :title="t('remote.renew')" :aria-label="t('remote.renew')" @click="renewKey(k)"><RefreshCw :size="14" /></button>
            </span>
            <button class="small-btn remove" :title="t('remote.remove')" :aria-label="t('remote.remove')" @click="removeKey(k)"><Trash2 :size="14" /></button>
          </template>
        </div>
      </div>
      <div v-if="qrKey && remoteConfig.enabled" class="rqr">
        <div class="rqr-code" v-html="qrSvg"></div>
        <div class="col">
          <span class="mono small rqr-link">{{ qrLink }}</span>
          <span class="muted small">{{ t('remote.qrHint') }}</span>
        </div>
      </div>
      <div class="adds">
        <button class="small-btn add-web" @click="addKey"><Plus :size="13" /> {{ t('remote.addKey') }}</button>
      </div>
      <details class="help">
        <summary>{{ t('settings.howItWorks') }}</summary>
        <p>{{ t('remote.help') }}</p>
      </details>
    </section>

    <section class="group">
      <h4 class="group-head">MIDI</h4>
      <label class="srow">
        <span class="srow-label">{{ t('settings.on') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="s.midi.enabled" :disabled="!midiState.supported" /> <span>{{ t('settings.midiEnable') }}</span></span>
      </label>
      <div class="srow">
        <span class="srow-label">{{ t('settings.midiIn') }}</span>
        <div class="srow-control">
          <select v-model="s.midi.inputId" :disabled="!s.midi.enabled" :aria-label="t('settings.midiIn')">
            <option value="">{{ t('settings.midiAllInputs') }}</option>
            <option v-for="i in midiState.inputs" :key="i.id" :value="i.id">{{ i.name }}</option>
          </select>
        </div>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.status') }}</span>
        <div class="srow-control">
          <span class="status">
            <span class="dot" :class="{ on: midiState.supported && !midiState.error && midiState.inputs.length }"></span>
            <span>{{ !midiState.supported ? t('settings.midiUnsupported') : midiState.error || t('settings.midiInputs', { n: midiState.inputs.length }) }}</span>
          </span>
        </div>
        <p v-if="midiState.last" class="srow-hint">{{ t('settings.midiLast') }}: <span class="mono">{{ midiState.last }}</span></p>
      </div>
      <div v-if="s.midi.enabled && s.midi.msc" class="srow">
        <span class="srow-label">MSC</span>
        <div class="srow-control">
          <label class="msc-check"><input type="checkbox" v-model="s.midi.msc.enabled" /> {{ t('settings.mscIn') }}</label>
          <span class="sublabel">{{ t('midiOut.mscDevice') }}</span>
          <input class="num-input" type="number" min="0" max="127" v-model.number="s.midi.msc.device" :aria-label="t('midiOut.mscDevice')" />
        </div>
        <p v-if="s.midi.enabled && s.midi.msc?.enabled" class="srow-hint">{{ t('settings.mscInHint') }}</p>
      </div>
      <div v-if="s.midi.enabled" class="srow">
        <span class="srow-label">{{ t('settings.midiCommands') }}</span>
        <div class="srow-control">
          <div class="midi-ws">
            <template v-for="k in (['go', 'stop', 'pause'] as const)" :key="k">
              <span>{{ t(`settings.midi.${k}`) }}</span>
              <span class="mono small">{{ describe(s.midi[k]) }}</span>
              <button class="small-btn" :aria-pressed="learningKey === k" @click="learn(k)">{{ learningKey === k ? t('trig.midiListening') : t('trig.midiLearn') }}</button>
              <button
                class="small-btn"
                :disabled="!s.midi[k].enabled"
                :aria-label="t('settings.midiClear')"
                :title="t('settings.midiClear')"
                @click="s.midi[k].enabled = false; show.lastInfo = t('settings.midiCleared', { name: t(`settings.midi.${k}`) })"
              >
                <X :size="14" />
              </button>
            </template>
          </div>
        </div>
      </div>
      <!-- last: output for MIDI cues, not control -->
      <div class="srow">
        <span class="srow-label">{{ t('midiOut.defaultOutput') }}</span>
        <div class="srow-control">
          <select v-model="s.midi.outputId" :disabled="!midiState.supported" :aria-label="t('midiOut.defaultOutput')">
            <option value="">{{ t('midiOut.defaultNone') }}</option>
            <option v-for="o in midiState.outputs" :key="o.id" :value="o.id">{{ o.name }}</option>
          </select>
          <button :disabled="!midiState.supported" @click="testMidiOut">{{ t('midiOut.test') }}</button>
        </div>
      </div>
    </section>

    <section class="group">
      <h4 class="group-head">{{ t('settings.timecode') }}</h4>
      <p class="group-hint">{{ t('settings.timecodeHint') }}</p>
      <label class="srow">
        <span class="srow-label">{{ t('settings.on') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="s.timecode.enabled" :disabled="s.timecode.source === 'mtc' && !midiState.supported" /> <span>{{ t('settings.timecodeEnable') }}</span></span>
      </label>
      <div class="srow">
        <span class="srow-label">{{ t('settings.source') }}</span>
        <div class="srow-control">
          <select v-model="s.timecode.source" :aria-label="t('settings.timecodeSource')">
            <option value="mtc">MTC (MIDI)</option>
            <option value="ltc" :disabled="!isTauri">{{ t('settings.timecodeLtc') }}{{ isTauri ? '' : ' · ' + t('settings.desktopOnly') }}</option>
          </select>
        </div>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.midiIn') }}</span>
        <div class="srow-control">
          <select v-if="s.timecode.source === 'mtc'" v-model="s.timecode.midiInputId" :disabled="!s.timecode.enabled" :aria-label="t('settings.timecodeInput')">
            <option value="">{{ t('settings.midiAllInputs') }}</option>
            <option v-for="i in midiState.inputs" :key="i.id" :value="i.id">{{ i.name }}</option>
          </select>
          <template v-else>
            <select v-model="s.timecode.ltcInput" :aria-label="t('settings.timecodeLtcInput')">
              <option value="" disabled>{{ t('settings.timecodeLtcPick') }}</option>
              <option v-for="i in s.inputs" :key="i.id" :value="i.id">{{ show.inputName(i.id) }}</option>
            </select>
            <select v-model.number="s.timecode.ltcChannel" :aria-label="t('settings.timecodeLtcChannel')">
              <option v-for="(c, k) in s.inputs.find((i) => i.id === s.timecode.ltcInput)?.channels ?? [0]" :key="k" :value="k">{{ t('input.ch', { n: c + 1 }) }}</option>
            </select>
          </template>
        </div>
        <p v-if="s.timecode.source === 'ltc' && !s.inputs.length" class="srow-hint">{{ t('settings.timecodeNoInputs') }}</p>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.timecodeRate') }}</span>
        <div class="srow-control">
          <select v-model.number="s.timecode.fps" :aria-label="t('settings.timecodeRate')">
            <option v-for="r in TC_RATES" :key="r" :value="r">{{ r === 29.97 ? t('tc.rateDf') : `${r} fps` }}</option>
          </select>
        </div>
      </div>
      <div v-if="s.timecode.enabled" class="srow">
        <span class="srow-label">{{ t('settings.status') }}</span>
        <div class="srow-control">
          <span v-if="timecodeState.text" class="status">
            <span class="dot" :class="{ on: timecodeState.running }"></span>
            <span><span class="mono">{{ timecodeState.text }}</span> · {{ timecodeState.running ? t('settings.timecodeRunning') : t('settings.timecodeStopped') }}</span>
          </span>
          <span v-else class="status">
            <span class="dot"></span>
            <span>{{ s.timecode.source === 'ltc' ? t('settings.timecodeWaitingLtc') : t('settings.timecodeWaiting') }}</span>
          </span>
        </div>
      </div>
    </section>

    <section v-if="isTauri" class="group">
      <h4 class="group-head">OSC</h4>
      <p class="group-hint">{{ t('settings.oscHint') }}</p>
      <label class="srow">
        <span class="srow-label">{{ t('settings.on') }}</span>
        <span class="srow-control"><input type="checkbox" v-model="s.osc.enabled" /> <span>{{ t('settings.oscEnable') }}</span></span>
      </label>
      <div class="srow">
        <span class="srow-label">{{ t('settings.port') }}</span>
        <div class="srow-control">
          <input class="num-input" type="number" min="1024" max="65535" v-model.lazy.number="s.osc.port" :aria-label="t('settings.port')" />
        </div>
      </div>
      <div class="srow">
        <span class="srow-label">{{ t('settings.oscPasscode') }}</span>
        <div class="srow-control">
          <input v-model.lazy.trim="s.osc.passcode" :placeholder="t('settings.noPasscode')" :aria-label="t('settings.oscPasscode')" />
        </div>
      </div>
      <div v-if="osc" class="srow">
        <span class="srow-label">{{ t('settings.status') }}</span>
        <div class="srow-control">
          <span class="status"><span class="dot" :class="{ on: osc.running }"></span><span>{{ osc.running ? t('settings.oscRunning', { n: osc.tcp_clients + osc.subscribers }) : t('common.off') }}</span></span>
        </div>
      </div>
    </section>

  </div>
</template>
