<script setup lang="ts">
import { computed, onBeforeUnmount, ref } from 'vue'
import { Plus, Star, Trash2, X } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { TRANSITION_MODES, transitionLabel } from '../stores/transport'
import { audioEngine } from '../engine/audioEngine'
import { videoBridge } from '../engine/videoBridge'
import { isTauri, openBackupFolder, tauriInvoke } from '../platform'
import { t, localePref, systemLocale, type MessageKey } from '../i18n'
import TimeInput from './TimeInput.vue'
import DevicePicker from './DevicePicker.vue'
import Modal from './dialogs/Modal.vue'
import BusSelect from './BusSelect.vue'
import { oscStatus } from '../engine/oscControl'
import { midiState, learnMidi, applyLearned, cancelLearn, describeMidi, getMidiAccess, sendMidiBytes } from '../engine/midi'
import { CART_BUS, FIXED_BUSES, isWebTarget, NDI_RATES, NDI_SIZES, type BusId, type MidiTrigger, type NativeRouting } from '../types'
import { nativeAudio, type NativeDeviceStatus } from '../engine/nativeAudio'
import type { EngineBusId } from '../engine/audioEngine'

const emit = defineEmits<{ close: []; open: [dialog: 'relink' | 'collect'] }>()
const show = useShowStore()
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

async function openBackups() {
  try {
    await openBackupFolder()
  } catch (e) {
    show.lastError = String(e)
  }
}
const s = computed(() => show.show.settings)
const supportsSink = audioEngine().supportsDeviceSelection

// ---------- native engine: device, output channels, block size, measured latency ----------
const native = nativeAudio()
/** desktop app: buses play through the native engine (browser: the web pickers) */
const nativeOn = computed(() => native.available)
const BUFFERS = [0, 32, 64, 128, 256, 512, 1024, 2048]
const RATES = [0, 44100, 48000, 88200, 96000, 176400, 192000]
if (native.available) native.devices().catch(() => {})

function deviceChannels(dev: string): number {
  const d = native.info.devices.find((x) => (dev ? x.id === dev : x.isDefault))
  // ASIO drivers are listed without loading them: their channels come from the open stream
  const open = native.info.status.find((s) => s.ok && (dev ? s.device === dev : !s.device))
  return Math.max(2, d?.channels || open?.channels || 2)
}
/** 's<start>' = stereo pair from that channel, 'm<n>' = mono on channel n (0-based) */
function routeValue(r: NativeRouting) {
  return (r.outMono ? 'm' : 's') + r.outStart
}
function setRoute(r: NativeRouting, v: string) {
  r.outMono = v[0] === 'm'
  r.outStart = Number(v.slice(1)) || 0
}
function channelOptions(r: NativeRouting) {
  const n = Math.max(deviceChannels(r.nativeDevice), r.outStart + (r.outMono ? 1 : 2))
  const out: { value: string; label: string }[] = []
  for (let c = 0; c + 1 < n; c += 2) out.push({ value: 's' + c, label: t('settings.channelsPair', { a: c + 1, b: c + 2 }) })
  for (let c = 0; c < n; c++) out.push({ value: 'm' + c, label: t('settings.channelMono', { n: c + 1 }) })
  // a pair starting on an odd channel, kept if the show uses one
  if (!r.outMono && r.outStart % 2) out.unshift({ value: 's' + r.outStart, label: t('settings.channelsPair', { a: r.outStart + 1, b: r.outStart + 2 }) })
  return out
}
/** what belongs to the bus itself: its device failing, the last GO-to-sound time */
function statusOf(id: EngineBusId): string[] {
  const d = native.info.status.find((x) => x.buses.includes(id))
  if (d && !d.ok) return [t('settings.deviceError', { error: d.error })]
  const go = native.info.startLatency[id]
  return go ? [t('settings.goLatency', { ms: go.toFixed(1) })] : []
}

// ---------- devices in use: one row per open device, block size for ASIO ----------
function busLabel(id: string): string {
  return id === 'audition' ? t('audition.name') : show.busName(id as BusId)
}
function deviceLabel(d: NativeDeviceStatus): string {
  const own = show.virtualDeviceName(d.device)
  if (own) return own
  if (d.ok) return d.name
  // a device that did not open: its name from the list, or from its id
  return native.info.devices.find((x) => x.id === d.device)?.name ?? (d.device.replace(/^[^:]*:/, '') || t('device.systemDefault'))
}
const deviceRows = computed(() => [...native.info.status].sort((a, b) => Number(b.ok) - Number(a.ok) || a.host.localeCompare(b.host)))
function bufferOf(device: string): number {
  return s.value.audioBuffers[device] ?? 0
}
function setBuffer(device: string, frames: number) {
  if (frames > 0) s.value.audioBuffers[device] = frames
  else delete s.value.audioBuffers[device]
}
function rateOf(device: string): number {
  return s.value.audioRates[device] ?? 0
}
function setRate(device: string, rate: number) {
  if (rate > 0) s.value.audioRates[device] = rate
  else delete s.value.audioRates[device]
}
const systemLangName = computed(() => (systemLocale() === 'it' ? 'Italiano' : 'English'))

const bridge = videoBridge()
/** bumped when an output connects / leaves, so URLs and dots refresh */
const outputsTick = ref(0)
bridge.onStatus = () => outputsTick.value++
function webUrl(id: string): string {
  void outputsTick.value
  return bridge.webUrl(id)
}
function webConnected(id: string): boolean {
  void outputsTick.value
  return !!bridge.ready[id]
}
const copied = ref('')
async function copyUrl(id: string) {
  await navigator.clipboard.writeText(webUrl(id))
  copied.value = id
  setTimeout(() => (copied.value = ''), 1500)
}
const osc = ref<Awaited<ReturnType<typeof oscStatus>>>(null)
async function refreshOsc() {
  osc.value = await oscStatus()
}
refreshOsc()
const oscTimer = setInterval(() => {
  refreshOsc()
  if (nativeOn.value) native.refreshStatus().catch(() => {})
}, 1500)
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
  return tr.enabled ? describeMidi(tr) : '—'
}

/** NDI: '' = runtime there, else what is missing */
const ndiRuntime = ref('')
if (isTauri)
  tauriInvoke<string>('video_ndi_runtime')
    .then((e) => (ndiRuntime.value = e))
    .catch(() => {})
/** the CueRider OBS plugin: in the app, installed into OBS from here */
interface PluginStatus {
  available: boolean
  obsFound: boolean
  installed: boolean
  current: boolean
  path: string
}
const plugin = ref<PluginStatus | null>(null)
const installing = ref(false)
const pluginError = ref('')
if (isTauri)
  tauriInvoke<PluginStatus>('obs_plugin_status')
    .then((p) => (plugin.value = p))
    .catch(() => {})
const pluginLine = computed(() => {
  const p = plugin.value
  if (!p) return ''
  if (pluginError.value) return pluginError.value
  if (!p.available) return t('settings.obsPluginMissing')
  if (p.current) return t('settings.obsPluginOk')
  if (p.installed) return t('settings.obsPluginOld')
  return p.obsFound ? t('settings.obsPluginNotInstalled') : t('settings.obsNotFound')
})
async function installPlugin() {
  installing.value = true
  pluginError.value = ''
  try {
    plugin.value = await tauriInvoke<PluginStatus>('obs_plugin_install')
  } catch (e) {
    pluginError.value = String((e as Error)?.message ?? e)
  } finally {
    installing.value = false
  }
}
function setNdiSize(o: { width: number; height: number }, v: string) {
  const [w, h] = v.split('x').map(Number)
  o.width = w
  o.height = h
}
function ndiState(id: string) {
  void outputsTick.value
  return bridge.ndi[id]
}
function ndiLabel(id: string): string {
  const st = ndiState(id)
  if (!st) return ''
  if (st.error) return st.error
  return st.receivers ? t('outputMenu.receivers', { n: st.receivers }) : t('outputMenu.noReceivers')
}

/** the graphics card hardware decoding uses ('' = none) */
const gpu = ref<string | null>(null)
if (isTauri)
  tauriInvoke<string>('video_hardware')
    .then((name) => (gpu.value = name))
    .catch(() => (gpu.value = ''))

function identify() {
  const names: Record<string, string> = {}
  for (const o of show.videoOutputs) if (o.on) names[o.id] = o.name
  bridge.post({ t: 'identify', text: show.show.name, names })
}

const BUS_HINT: Partial<Record<BusId, MessageKey>> = { queue: 'settings.queueHint', cart: 'settings.cartHint' }
/** what an empty name field stands for */
function busPlaceholder(id: BusId, i: number): string {
  return ['queue', 'cart', 'bus2', 'bus3', 'bus4'].includes(id) ? t(`bus.${id}` as MessageKey) : t('bus.generic', { n: i + 1 })
}
function busHint(id: BusId) {
  const k = BUS_HINT[id]
  return k ? t(k) : ''
}

// ---------- accordion: which sections are open (remembered on this machine) ----------
type Section = 'outputs' | 'playback' | 'control' | 'video'
const OPEN_KEY = 'cuerider.settings.open'
function loadOpen(): Section[] {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY) ?? 'null')
    if (Array.isArray(v)) return v
  } catch {
    /* storage unavailable → default */
  }
  return ['outputs']
}
const openSections = ref(new Set<Section>(loadOpen()))
function onToggle(sec: Section, e: Event) {
  const isOpen = (e.target as HTMLDetailsElement).open
  if (isOpen === openSections.value.has(sec)) return
  if (isOpen) openSections.value.add(sec)
  else openSections.value.delete(sec)
  try {
    localStorage.setItem(OPEN_KEY, JSON.stringify([...openSections.value]))
  } catch {
    /* not persisted */
  }
}
</script>

<template>
  <Modal :title="t('settings.title')" :width="880" @close="emit('close')">
    <template #head>
      <label class="lang">
        <span class="muted">{{ t('settings.language') }}</span>
        <select v-model="localePref">
          <option value="auto">{{ t('settings.languageAuto', { lang: systemLangName }) }}</option>
          <option value="it">Italiano</option>
          <option value="en">English</option>
        </select>
      </label>
    </template>

    <div class="settings">
      <details :open="openSections.has('outputs')" @toggle="onToggle('outputs', $event)">
        <summary>{{ t('settings.outputs') }}</summary>
        <div class="buses">
          <span class="th">{{ t('settings.busName') }}</span>
          <span class="th">{{ t('settings.busDevice') }}</span>
          <span class="th"></span>
          <template v-for="(id, i) in show.visibleBuses" :key="id">
            <div class="bus-name" :class="{ off: s.buses[id].enabled === false }">
              <span class="num mono"><Star v-if="id === CART_BUS" :size="13" /><template v-else>{{ i + 1 }}</template></span>
              <input v-model="s.buses[id].enabled" type="checkbox" class="on-off" :title="t('settings.busOnTitle')" :aria-label="t('settings.busOnTitle')" />
              <input v-model="s.buses[id].name" :placeholder="busPlaceholder(id, i)" />
              <button
                v-if="!FIXED_BUSES.includes(id)"
                type="button"
                class="icon remove"
                :title="t('settings.removeBus')"
                :aria-label="t('settings.removeBus')"
                @click="show.removeBus(id)"
              >
                <Trash2 :size="14" />
              </button>
            </div>
            <div v-if="nativeOn" class="native-dev" :class="{ off: s.buses[id].enabled === false }">
              <DevicePicker native v-model="s.buses[id].nativeDevice" />
              <select class="chan" :title="t('settings.busChannels')" :value="routeValue(s.buses[id])" @change="setRoute(s.buses[id], ($event.target as HTMLSelectElement).value)">
                <option v-for="o in channelOptions(s.buses[id])" :key="o.value" :value="o.value">{{ o.label }}</option>
              </select>
            </div>
            <DevicePicker v-else-if="supportsSink" v-model="s.buses[id].deviceId" />
            <span v-else class="muted small">—</span>
            <span class="muted small bus-info">
              <span v-if="s.buses[id].enabled === false" class="warn">{{ t('settings.busOffHint') }}</span>
              <span>{{ busHint(id) }}</span>
              <template v-if="nativeOn">
                <span v-for="line in statusOf(id)" :key="line" class="mono">{{ line }}</span>
              </template>
            </span>
          </template>
        </div>
        <button type="button" class="add-bus" :disabled="!show.canAddBus" @click="show.addBus()"><Plus :size="14" /> {{ t('settings.addBus') }}</button>
        <p v-if="!supportsSink" class="muted small">{{ t('settings.noSink') }}</p>
        <div v-if="nativeOn && deviceRows.length" class="devices">
          <span class="th">{{ t('settings.devicesInUse') }}</span>
          <span class="th">{{ t('settings.rate') }}</span>
          <span class="th">{{ t('settings.buffer') }}</span>
          <span class="th"></span>
          <template v-for="d in deviceRows" :key="d.device + d.ok">
            <div class="dev-name">
              <span class="host mono">{{ d.host }}</span>
              <span class="col">
                <span class="name" :class="{ bad: !d.ok }">{{ deviceLabel(d) }}</span>
                <span class="muted small">{{ d.buses.filter((b) => b !== 'audition' || s.audition.enabled).map(busLabel).join(', ') }}</span>
              </span>
            </div>
            <select v-if="d.host === 'ASIO'" :title="t('settings.rateHint')" :value="rateOf(d.device)" @change="setRate(d.device, Number(($event.target as HTMLSelectElement).value))">
              <option v-for="r in RATES" :key="r" :value="r">{{ r ? t('settings.rateKhz', { n: r / 1000 }) : t('settings.bufferDefault') }}</option>
            </select>
            <span v-else class="muted small">{{ d.ok ? t('settings.rateFixed', { n: d.rate / 1000 }) : '—' }}</span>
            <select v-if="d.host === 'ASIO'" :title="t('settings.bufferHint')" :value="bufferOf(d.device)" @change="setBuffer(d.device, Number(($event.target as HTMLSelectElement).value))">
              <option v-for="b in BUFFERS" :key="b" :value="b">{{ b ? t('settings.bufferFrames', { n: b }) : t('settings.bufferDefault') }}</option>
            </select>
            <span v-else class="muted small">{{ d.ok ? t('settings.bufferFixed', { n: d.bufferFrames }) : '—' }}</span>
            <span class="muted small mono dev-status">
              <template v-if="d.ok">
                <span>{{ t('settings.deviceSpec', { rate: d.rate / 1000, ch: d.channels }) }}</span>
                <span>{{ t('settings.deviceBlock', { frames: d.bufferFrames, ms: ((d.bufferFrames / d.rate) * 1000).toFixed(1) }) }}</span>
                <span>{{ t('settings.outLatency', { out: d.latencyMs.toFixed(1) }) }}</span>
              </template>
              <span v-else class="bad">{{ t('settings.deviceError', { error: d.error }) }}</span>
            </span>
          </template>
        </div>
        <div class="audition">
          <label class="check"><input type="checkbox" v-model="s.audition.enabled" /> {{ t('audition.enable') }}</label>
          <div v-if="s.audition.enabled" class="audition-row">
            <div v-if="nativeOn" class="native-dev">
              <DevicePicker native v-model="s.audition.nativeDevice" />
              <select class="chan" :title="t('settings.busChannels')" :value="routeValue(s.audition)" @change="setRoute(s.audition, ($event.target as HTMLSelectElement).value)">
                <option v-for="o in channelOptions(s.audition)" :key="o.value" :value="o.value">{{ o.label }}</option>
              </select>
            </div>
            <DevicePicker v-else-if="supportsSink" v-model="s.audition.deviceId" />
            <input type="range" min="-40" max="10" step="0.5" v-model.number="s.audition.volume" @dblclick="s.audition.volume = 0" />
            <span class="mono small">{{ s.audition.volume.toFixed(1) }} dB</span>
          </div>
          <span v-if="nativeOn && statusOf('audition').length" class="muted small mono">{{ statusOf('audition').join(' · ') }}</span>
          <span class="muted small">{{ t('audition.hint') }}</span>
        </div>
      </details>

      <details :open="openSections.has('playback')" @toggle="onToggle('playback', $event)">
        <summary>{{ t('settings.playback') }}</summary>
        <div class="fields">
          <div class="field wide">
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
          </div>
          <div class="field">
            <label>{{ t('settings.panicFade') }}</label>
            <div class="col">
              <TimeInput v-model="s.panicFade" />
              <span class="muted small">{{ t('settings.panicHint') }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t('settings.afterPlay') }}</label>
            <label class="check"><input type="checkbox" v-model="s.autoRemovePlayed" /> {{ t('settings.autoRemove') }}</label>
          </div>
          <div class="field">
            <label>{{ t('settings.doubleClick') }}</label>
            <div class="col">
              <label class="check"><input type="checkbox" v-model="s.goOnDoubleClick" /> {{ t('settings.goOnDoubleClick') }}</label>
              <span class="muted small">{{ t('settings.goOnDoubleClickHint') }}</span>
            </div>
          </div>
          <div class="field wide">
            <label>{{ t('settings.loudnessTarget') }}</label>
            <div class="col">
              <div class="row">
                <input type="number" min="-40" max="-5" step="0.5" v-model.number="s.loudnessTarget" style="width: 80px" /> LUFS
                <label class="check"><input type="checkbox" v-model="s.loudnessAuto" :disabled="!isTauri || s.loudnessAutoNormalize" /> {{ t('settings.loudnessAuto') }}</label>
              </div>
              <label class="check"><input type="checkbox" v-model="s.loudnessAutoNormalize" :disabled="!isTauri" /> {{ t('settings.loudnessAutoNormalize') }}</label>
              <span v-if="s.loudnessAutoNormalize" class="muted small">{{ t('settings.loudnessAutoNormalizeHint') }}</span>
              <span class="muted small">{{ t('settings.loudnessHint') }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t('settings.goLock') }}</label>
            <div class="row"><input type="number" min="0" max="2000" step="50" v-model.number="s.goLockMs" style="width: 90px" /> ms</div>
          </div>
        </div>
      </details>

      <details :open="openSections.has('control')" @toggle="onToggle('control', $event)">
        <summary>{{ t('settings.control') }}</summary>
        <div class="fields">
          <div class="field">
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
              </div>
              <div v-if="osc" class="row">
                <span class="dot" :class="{ on: osc.running }"></span>
                <span class="small" :class="osc.running ? 'ok' : 'muted'">{{ osc.running ? t('settings.oscRunning', { tcp: osc.tcp_clients, subs: osc.subscribers }) : t('settings.oscOff') }}</span>
              </div>
              <span class="muted small">{{ isTauri ? t('settings.oscHint') : t('settings.desktopOnly') }}</span>
            </div>
          </div>
          <div class="field">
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
              <div class="midi-out">
                <span>{{ t('midiOut.defaultOutput') }}</span>
                <select v-model="s.midi.outputId" :disabled="!midiState.supported">
                  <option value="">{{ t('midiOut.defaultNone') }}</option>
                  <option v-for="o in midiState.outputs" :key="o.id" :value="o.id">{{ o.name }}</option>
                </select>
                <button class="small-btn" :disabled="!midiState.supported" @click="testMidiOut">{{ t('midiOut.test') }}</button>
              </div>
              <div v-if="s.midi.enabled" class="midi-ws">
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
        </div>
      </details>

      <details :open="openSections.has('video')" @toggle="onToggle('video', $event)">
        <summary>{{ t('cueType.video') }}</summary>
        <div class="fields">
          <div class="field">
            <label>{{ t('settings.videoTarget') }}</label>
            <div class="col">
              <select v-model="s.videoTarget">
                <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
              </select>
              <span class="muted small">{{ t('settings.videoTargetHint') }}</span>
            </div>
          </div>
          <div class="field">
            <label>{{ t('settings.videoBus') }}</label>
            <div class="col">
              <BusSelect
                v-model="s.videoBus"
                :auto-label="isWebTarget(s.videoTarget, s) ? t('insp.outputAutoObs') : t('insp.outputAuto')"
                :embed-label="isWebTarget(s.videoTarget, s) ? t('insp.outputEmbed') : undefined"
              />
              <span class="muted small">{{ t('settings.videoBusHint') }}</span>
            </div>
          </div>
          <div class="field wide">
            <label>{{ t('settings.videoBuses') }}</label>
            <div class="col">
              <!-- output windows (drawn by the app) -->
              <div class="bus-kind">{{ t('settings.windowOutputs') }}</div>
              <div v-for="(o, i) in s.windowOutputs" :key="o.id" class="web-out" :class="{ off: o.enabled === false }">
                <input type="checkbox" class="on-off" :checked="o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="o.enabled = ($event.target as HTMLInputElement).checked" />
                <input v-model="o.name" class="web-name" :placeholder="i === 0 ? t('insp.targetWindow') : t('out.windowN', { n: i + 1 })" :aria-label="t('settings.outputName')" />
                <span class="muted small">{{ t('settings.windowHint') }}</span>
                <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeOutput')" :aria-label="t('settings.removeOutput')" @click="show.removeVideoOutput(o.id)">
                  <Trash2 :size="14" />
                </button>
              </div>
              <!-- NDI sources (drawn by the app, sent on the network) -->
              <div v-if="isTauri || s.ndiOutputs.length" class="bus-kind">{{ t('settings.ndiOutputs') }}</div>
              <span v-if="ndiRuntime" class="warn small">{{ ndiRuntime }}</span>
              <div v-for="(o, i) in s.ndiOutputs" :key="o.id" class="web-out" :class="{ off: o.enabled === false }">
                <input type="checkbox" class="on-off" :checked="o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="o.enabled = ($event.target as HTMLInputElement).checked" />
                <input v-model="o.name" class="web-name" :placeholder="t('out.ndiN', { n: i + 1 })" :aria-label="t('settings.outputName')" />
                <select :value="`${o.width}x${o.height}`" :aria-label="t('settings.ndiSize')" @change="setNdiSize(o, ($event.target as HTMLSelectElement).value)">
                  <option v-for="[w, h] in NDI_SIZES" :key="w" :value="`${w}x${h}`">{{ w }}×{{ h }}</option>
                </select>
                <select v-model.number="o.fps" :aria-label="t('settings.ndiFps')">
                  <option v-for="f in NDI_RATES" :key="f" :value="f">{{ f === 29 ? '29.97' : f === 59 ? '59.94' : f }} fps</option>
                </select>
                <span class="dot" :class="{ on: !!ndiState(o.id)?.receivers }"></span>
                <span class="small" :class="ndiState(o.id)?.receivers ? 'ok' : 'muted'">{{ ndiLabel(o.id) }}</span>
                <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeOutput')" :aria-label="t('settings.removeOutput')" @click="show.removeVideoOutput(o.id)">
                  <Trash2 :size="14" />
                </button>
              </div>
              <!-- sources of the CueRider OBS plugin -->
              <div v-if="isTauri || s.obsOutputs.length" class="bus-kind">{{ t('settings.obsOutputs') }}</div>
              <div v-for="(o, i) in s.obsOutputs" :key="o.id" class="web-out" :class="{ off: o.enabled === false }">
                <input type="checkbox" class="on-off" :checked="o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="o.enabled = ($event.target as HTMLInputElement).checked" />
                <input v-model="o.name" class="web-name" :placeholder="t('out.obsN', { n: i + 1 })" :aria-label="t('settings.outputName')" />
                <select :value="`${o.width}x${o.height}`" :aria-label="t('settings.ndiSize')" @change="setNdiSize(o, ($event.target as HTMLSelectElement).value)">
                  <option v-for="[w, h] in NDI_SIZES" :key="w" :value="`${w}x${h}`">{{ w }}×{{ h }}</option>
                </select>
                <select v-model.number="o.fps" :aria-label="t('settings.ndiFps')">
                  <option v-for="f in [25, 30, 50, 60]" :key="f" :value="f">{{ f }} fps</option>
                </select>
                <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeOutput')" :aria-label="t('settings.removeOutput')" @click="show.removeVideoOutput(o.id)">
                  <Trash2 :size="14" />
                </button>
              </div>
              <div v-if="isTauri && plugin" class="row plugin">
                <span class="small" :class="plugin.current ? 'ok' : 'muted'">{{ pluginLine }}</span>
                <button v-if="plugin.available && !plugin.current" type="button" class="small-btn" :disabled="installing" @click="installPlugin">
                  {{ plugin.installed ? t('settings.obsPluginUpdate') : t('settings.obsPluginInstall') }}
                </button>
              </div>
              <!-- web outputs (pages for OBS, other screens or PCs) -->
              <div class="bus-kind">{{ t('settings.webOutputs') }}</div>
              <div v-for="(o, i) in s.webOutputs" :key="o.id" class="web-out" :class="{ off: o.enabled === false }">
                <input type="checkbox" class="on-off" :checked="o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="o.enabled = ($event.target as HTMLInputElement).checked" />
                <input v-model="o.name" class="web-name" :placeholder="t('webOut.default', { n: i + 1 })" :aria-label="t('settings.webOutputName')" />
                <template v-if="webUrl(o.id)">
                  <code class="url">{{ webUrl(o.id) }}</code>
                  <button class="small-btn" @click="copyUrl(o.id)">{{ copied === o.id ? t('settings.copied') : t('settings.copy') }}</button>
                  <span class="dot" :class="{ on: webConnected(o.id) }"></span>
                  <span class="small" :class="webConnected(o.id) ? 'ok' : 'muted'">{{ webConnected(o.id) ? t('settings.connected') : t('settings.notConnected') }}</span>
                </template>
                <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeWebOutput')" :aria-label="t('settings.removeWebOutput')" @click="show.removeVideoOutput(o.id)">
                  <Trash2 :size="14" />
                </button>
              </div>
              <div class="row">
                <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addWindowOutput()"><Plus :size="13" /> {{ t('settings.addWindow') }}</button>
                <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addNdiOutput()"><Plus :size="13" /> {{ t('settings.addNdi') }}</button>
                <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addObsOutput()"><Plus :size="13" /> {{ t('settings.addObs') }}</button>
                <button type="button" class="small-btn add-web" @click="show.addWebOutput()"><Plus :size="13" /> {{ t('settings.addWebOutput') }}</button>
                <span v-if="!webUrl(s.webOutputs[0]?.id ?? 'x') && !isTauri" class="muted small">{{ t('settings.desktopOnly') }}</span>
              </div>
              <span class="muted small">{{ t('settings.webHint') }}</span>
              <span v-if="isTauri" class="muted small">{{ t('settings.ndiHint') }}</span>
              <span v-if="isTauri" class="muted small">{{ t('settings.obsHint') }}</span>
              <span class="muted small">{{ t('settings.busAudioHint') }}</span>
            </div>
          </div>
          <div v-if="isTauri" class="field">
            <label>{{ t('settings.videoDecode') }}</label>
            <div class="col">
              <label class="check"><input type="checkbox" v-model="s.videoHardwareDecode" /> {{ t('settings.videoHardware') }}</label>
              <span class="muted small">
                {{ gpu === null ? '' : gpu ? t('settings.videoHardwareGpu', { gpu }) : t('settings.videoHardwareNone') }}
                {{ t('settings.videoHardwareHint') }}
              </span>
            </div>
          </div>
          <div class="field">
            <label>{{ t('settings.screens') }}</label>
            <div class="col"><button class="small-btn" @click="identify">{{ t('settings.identify') }}</button></div>
          </div>
        </div>
      </details>

      <div v-if="isTauri" class="backups">
        <div class="col">
          <strong>{{ t('settings.showFiles') }}</strong>
          <span class="muted small">{{ t('settings.showFilesHint') }}</span>
        </div>
        <button @click="emit('open', 'relink')" :disabled="!show.missingFiles.size">{{ t('relink.open') }}</button>
        <button @click="emit('open', 'collect')">{{ t('collect.open') }}</button>
      </div>
      <div v-if="isTauri" class="backups">
        <div class="col">
          <strong>{{ t('settings.backups') }}</strong>
          <span class="muted small">{{ t('settings.backupsHint') }}</span>
        </div>
        <button @click="openBackups">{{ t('settings.openBackups') }}</button>
      </div>

      <p class="muted small footer-note">
        {{ isTauri ? t('settings.footerDesktop') : t('settings.footerBrowser') }}
        {{ t('settings.footerSaved') }}
      </p>
    </div>
    <template #actions>
      <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
    </template>
  </Modal>
</template>

<style scoped>
.lang {
  display: flex;
  align-items: center;
  gap: 8px;
  font-size: 12px;
}
.settings {
  display: flex;
  flex-direction: column;
  gap: 8px;
}
details {
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--bg);
}
summary {
  cursor: pointer;
  padding: 8px 12px;
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-2);
  user-select: none;
}
summary:hover {
  color: var(--text);
}
details[open] > summary {
  border-bottom: 1px solid var(--line);
}
details > :not(summary) {
  margin: 12px;
}
/* device picker + channels: the picker takes what is left, long names are cut */
.native-dev {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 84px;
  gap: 8px;
  min-width: 0;
}
.native-dev .chan {
  width: 100%;
  min-width: 0;
}
.audition-row .native-dev {
  flex: 1;
}
.bus-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  line-height: 1.35;
  overflow-wrap: anywhere;
}
/* devices in use: name, block size, status */
.devices {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 150px 150px minmax(0, 180px);
  gap: 8px 12px;
  align-items: center;
  margin-top: 14px;
  padding-top: 12px;
  border-top: 1px solid var(--line);
}
.dev-name {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
}
.dev-name .col {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.dev-name .name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.host {
  flex-shrink: 0;
  font-size: 10px;
  padding: 1px 6px;
  border: 1px solid var(--line);
  border-radius: 4px;
  color: var(--text-2);
}
.dev-status {
  display: flex;
  flex-direction: column;
  gap: 2px;
  line-height: 1.35;
}
.bad {
  color: var(--warn);
}
/* outputs: one row per bus */
.buses {
  display: grid;
  /* fixed name and device columns, so every row lines up; the info column wraps */
  grid-template-columns: 200px 340px minmax(0, 1fr);
  gap: 8px 12px;
  align-items: center;
}
/* narrow window: the info goes under the device */
@media (max-width: 780px) {
  .buses {
    grid-template-columns: 160px minmax(0, 1fr);
  }
  .buses .th:nth-child(3) {
    display: none;
  }
  .bus-info {
    grid-column: 2;
  }
  .devices {
    grid-template-columns: minmax(0, 1fr) 130px 130px;
  }
  .devices .th:nth-child(4) {
    display: none;
  }
  .dev-status {
    grid-column: 1 / -1;
  }
}
.th {
  font-size: 11px;
  color: var(--text-3);
}
.bus-name {
  display: flex;
  align-items: center;
  gap: 8px;
}
.bus-name input {
  flex: 1;
  min-width: 0;
}
.bus-name .remove {
  flex-shrink: 0;
  padding: 4px;
  color: var(--text-3);
}
.bus-name .remove:hover {
  color: var(--warn);
}
.web-out {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.web-out .web-name {
  width: 170px;
}
.web-out .remove {
  padding: 4px;
  color: var(--text-3);
  margin-left: auto;
}
.web-out .remove:hover {
  color: var(--warn);
}
.add-web {
  gap: 6px;
}
/* a bus that is off: dimmed, still editable */
.off input:not(.on-off),
.off select,
.off :deep(.picker),
.off .url {
  opacity: 0.5;
}
.on-off {
  flex-shrink: 0;
  margin: 0;
}
.bus-kind {
  font-size: 11px;
  text-transform: uppercase;
  letter-spacing: 0.05em;
  color: var(--text-3);
  margin-top: 6px;
}
.bus-kind:first-child {
  margin-top: 0;
}
.warn {
  color: var(--warn);
}
.add-bus {
  margin-top: 10px;
  gap: 6px;
}
.num {
  width: 16px;
  text-align: center;
  color: var(--text-3);
}
/* other sections: label + control pairs, two columns when there is room */
.fields {
  display: grid;
  grid-template-columns: repeat(auto-fit, minmax(360px, 1fr));
  gap: 14px 24px;
}
.field {
  display: grid;
  grid-template-columns: 120px minmax(0, 1fr);
  gap: 12px;
  align-items: start;
}
/* long device names / URLs reflow inside the field instead of pushing into the next column */
.field > .col {
  min-width: 0;
}
.field .row select {
  min-width: 0;
  max-width: 100%;
}
.field.wide {
  grid-column: 1 / -1;
}
.field .row {
  flex-wrap: wrap;
}
.field > label:first-child {
  color: var(--text-2);
  padding-top: 6px;
}
.backups {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 2px 0;
}
.backups .col {
  display: flex;
  flex-direction: column;
  gap: 2px;
  flex: 1;
}
.backups button {
  flex-shrink: 0;
}
.audition {
  display: flex;
  flex-direction: column;
  gap: 6px;
  margin-top: 10px;
  padding-top: 10px;
  border-top: 1px solid var(--line);
}
.audition-row {
  display: flex;
  align-items: center;
  gap: 10px;
}
.audition-row input[type='range'] {
  width: 140px;
}
.footer-note {
  margin: 4px 2px 0;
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
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 4px;
  padding: 3px 6px;
  user-select: all;
  overflow-wrap: anywhere;
  min-width: 0;
  max-width: 100%;
}
.midi-out {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-top: 6px;
  flex-wrap: wrap;
  max-width: 100%;
}
.midi-out select {
  min-width: 0;
  max-width: 100%;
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
.row.wrap {
  flex-wrap: wrap;
}
.small {
  font-size: 11px;
}
.small-btn {
  font-size: 12px;
  padding: 3px 8px;
}
</style>
