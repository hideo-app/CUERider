<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref } from 'vue'
import { ChevronRight, Copy, Plus, QrCode, RefreshCw, Star, Trash2, X } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../stores/show'
import type { CueType } from '../types'
import { TRANSITION_MODES, transitionLabel } from '../stores/transport'
import { audioEngine } from '../engine/audioEngine'
import { videoBridge } from '../engine/videoBridge'
import { isTauri, openBackupFolder, tauriInvoke } from '../platform'
import { t, localePref, systemLocale, type MessageKey } from '../i18n'
import TimeInput from './TimeInput.vue'
import DevicePicker from './DevicePicker.vue'
import Modal from './dialogs/Modal.vue'
import EffectsChain from './EffectsChain.vue'
import WebMediaSettings from './WebMediaSettings.vue'
import { fx, scanPlugins, setExtraPaths } from '../engine/effects'
import { exportPresets, importPresets } from '../engine/fxPresets'
import { openTextFile, saveTextFile } from '../platform'
import BusSelect from './BusSelect.vue'
import { oscStatus } from '../engine/oscControl'
import { addRemoteKey, remoteAddresses, remoteConfig, remoteError, remoteLink, remoteQr, remoteStatus, removeRemoteKey, renewRemoteKey, type RemoteKey, type RemoteStatus } from '../engine/remoteControl'
import { REMOTE_ROLES } from '../engine/remoteRoles'
import { midiState, learnMidi, applyLearned, cancelLearn, describeMidi, getMidiAccess, sendMidiBytes } from '../engine/midi'
import { CART_BUS, FIXED_BUSES, isWebTarget, MAX_OUTPUTS, NDI_RATES, NDI_SIZES, patchOf, VIRTUAL_DEVICE, type AudioInput, type AudioPatch, type FxSlot,
 type BusId, type Crosspoints, type MidiTrigger, type NdiOutput } from '../types'
import MatrixEditor from './MatrixEditor.vue'
import { patchChannels, routeDb, setOutputs } from '../model/matrix'
import { gainToDb } from '../utils/format'
import { TC_RATES } from '../engine/timecode'
import { timecodeState } from '../engine/timecodeIn'

import { nativeAudio, type NativeDeviceStatus } from '../engine/nativeAudio'
import type { EngineBusId } from '../engine/audioEngine'

const emit = defineEmits<{ close: []; open: [dialog: 'relink' | 'collect'] }>()
/** 'web': opened from the link import, on Files → Media from the web */
const props = defineProps<{ openAt?: 'web' }>()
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
/** a workspace with a passcode, in Show mode: its settings can be looked at, not changed */
const locked = computed(() => show.hasPasscode && !show.canEdit)

// ---------- workspace passcode ----------
const newPasscode = ref('')
async function applyPasscode(code: string) {
  await show.setPasscode(code)
  newPasscode.value = ''
}
const supportsSink = audioEngine().supportsDeviceSelection

// ---------- native engine: device, output channels, block size, measured latency ----------
const native = nativeAudio()
/** desktop app: buses play through the native engine (browser: the web pickers) */
const nativeOn = computed(() => native.available)
// effect presets of this computer, to and from a file
const PRESET_FILTER = { name: 'CueRider presets', extensions: ['cuerider-presets', 'json'] }
const presetNote = ref('')
async function exportFxPresets() {
  presetNote.value = (await saveTextFile(exportPresets(), 'effects.cuerider-presets', 'cuerider-presets')) ? t('fx.presetsExported') : ''
}
async function importFxPresets() {
  try {
    const text = await openTextFile(PRESET_FILTER)
    if (text) presetNote.value = t('fx.presetsImported', { n: importPresets(text) })
  } catch (e) {
    presetNote.value = String((e as Error)?.message ?? e)
  }
}
/** the effects dialog of a bus or an input */
const fxDialog = ref<{ owner: string; target: { effects?: FxSlot[] }; title: string } | null>(null)
if (native.available && !fx.scanned) void scanPlugins()
const BUFFERS = [0, 32, 64, 128, 256, 512, 1024, 2048]
const RATES = [0, 44100, 48000, 88200, 96000, 176400, 192000]
if (native.available) native.devices().catch(() => {})

function deviceChannels(dev: string): number {
  const d = native.info.devices.find((x) => (dev ? x.id === dev : x.isDefault))
  // ASIO drivers are listed without loading them: their channels come from the open stream
  const open = native.info.status.find((s) => s.ok && (dev ? s.device === dev : !s.device))
  return Math.max(2, d?.channels || open?.channels || 2)
}
// ---------- audio patches: a device, the cue outputs, and where each output goes ----------
const OUTPUT_COUNTS = Array.from({ length: MAX_OUTPUTS }, (_, i) => i + 1)
/** the patch whose routing matrix is open */
const openPatch = ref<string | null>(null)
/** channels of a patch's device (the app's own devices and browser outputs: two) */
function patchDeviceChannels(p: AudioPatch): number {
  const dev = nativeOn.value && !p.nativeDevice.startsWith(VIRTUAL_DEVICE) ? deviceChannels(p.nativeDevice) : 2
  return Math.max(dev, patchChannels(p))
}
/** routing as a grid: one row per cue output, one column per device channel */
function patchGrid(p: AudioPatch): Crosspoints {
  return Array.from({ length: p.outputs }, (_, o) => Array.from({ length: patchDeviceChannels(p) }, (_, c) => routeDb(p, o, c)))
}
function setPatchGrid(p: AudioPatch, m: Crosspoints) {
  p.routes = m.flatMap((row, out) => row.flatMap((db, ch) => (db === null ? [] : [{ out, ch, db }])))
}
function patchRows(p: AudioPatch): string[] {
  return Array.from({ length: p.outputs }, (_, i) => t('patch.outN', { n: i + 1 }))
}
function patchCols(p: AudioPatch): string[] {
  return Array.from({ length: patchDeviceChannels(p) }, (_, i) => String(i + 1))
}
/** "1→3 · 2→4": where each output goes, at a glance */
function routeSummary(p: AudioPatch): string {
  const parts = Array.from({ length: p.outputs }, (_, o) => {
    const chs = p.routes.filter((r) => r.out === o).map((r) => r.ch + 1)
    return `${o + 1}→${chs.length ? chs.join('+') : '∅'}`
  })
  return parts.join(' · ')
}
/** the buses (and the preview output) playing through a patch */
function patchUsers(p: AudioPatch): string {
  const names = show.visibleBuses.filter((id) => patchOf(s.value, id)?.id === p.id).map((id) => show.busName(id))
  if (s.value.audition.enabled && patchOf(s.value, 'audition')?.id === p.id) names.push(t('audition.name'))
  return names.length ? names.join(', ') : t('patch.unused')
}
/** the DAW plugin device of a patch: the one it already has, or one named after the patch */
function dawKey(p: AudioPatch): string {
  const prefix = `${VIRTUAL_DEVICE}daw:`
  return p.nativeDevice.startsWith(prefix) ? p.nativeDevice.slice(prefix.length) : p.id
}
function addPatch() {
  openPatch.value = show.addPatch()
}

// ---------- audio inputs: a device's channels (or a DAW track) that Mic cues play ----------
/** channels of an input's device (a DAW track: stereo; ASIO before it is open: 16) */
function inputDeviceChannels(i: AudioInput): number {
  if (i.device.startsWith('virtual:daw-in:')) return 2
  const d = native.info.devices.find((x) => x.input && (i.device ? x.id === i.device : x.isDefault))
  const st = native.inputs.status.find((x) => x.id === i.id)
  return Math.max(d?.channels || st?.deviceChannels || 16, ...i.channels.map((c) => c + 1))
}
/** 'm<n>' = channel n alone, 's<n>' = the pair n, n+1 (0-based) */
function inputRouteValue(i: AudioInput): string {
  return (i.channels.length >= 2 ? 's' : 'm') + (i.channels[0] ?? 0)
}
function setInputRoute(i: AudioInput, v: string) {
  const n = Number(v.slice(1)) || 0
  i.channels = v[0] === 's' ? [n, n + 1] : [n]
}
function inputRouteOptions(i: AudioInput) {
  const n = inputDeviceChannels(i)
  const out: { value: string; label: string }[] = []
  for (let c = 0; c + 1 < n; c += 2) out.push({ value: 's' + c, label: t('settings.channelsPair', { a: c + 1, b: c + 2 }) })
  for (let c = 0; c < n; c++) out.push({ value: 'm' + c, label: t('settings.channelMono', { n: c + 1 }) })
  const cur = inputRouteValue(i)
  if (!out.some((o) => o.value === cur)) out.unshift({ value: cur, label: cur[0] === 's' ? t('settings.channelsPair', { a: i.channels[0] + 1, b: i.channels[0] + 2 }) : t('settings.channelMono', { n: i.channels[0] + 1 }) })
  return out
}
function inputStatus(i: AudioInput): string {
  if (i.enabled === false) return t('input.off')
  const st = native.inputs.status.find((x) => x.id === i.id)
  if (!st) return ''
  if (!st.ok) return st.error || t('input.closed')
  const what = [st.host, st.rate ? t('settings.rateKhz', { n: st.rate / 1000 }) : '', st.name].filter(Boolean).join(' · ')
  return st.active ? what : `${what} · ${t('input.silent')}`
}
function inputMeter(i: AudioInput): number {
  const db = gainToDb(native.inputs.peaks[i.id] ?? 0)
  return Math.max(0, Math.min(100, ((db + 60) / 60) * 100))
}
// statuses (open, DAW track names) while the settings are open
let inputTimer: ReturnType<typeof setInterval> | null = null
if (native.available) {
  void native.refreshInputs()
  inputTimer = setInterval(() => void native.refreshInputs(), 1000)
}
onBeforeUnmount(() => {
  if (inputTimer) clearInterval(inputTimer)
})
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
  remote.value = await remoteStatus()
}

// ---------- remote control (kept on this computer, not in the show) ----------
const remote = ref<RemoteStatus | null>(null)
const remoteHosts = ref<string[]>([])
const remoteHost = ref('')
remoteAddresses().then((a) => (remoteHosts.value = a))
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

/** every video bus in one table: windows, NDI, OBS, web */
const videoRows = computed(() => {
  const st = s.value
  return [
    ...st.windowOutputs.map((o, i) => ({ kind: 'window' as const, o, placeholder: i === 0 ? t('insp.targetWindow') : t('out.windowN', { n: i + 1 }) })),
    ...st.ndiOutputs.map((o, i) => ({ kind: 'ndi' as const, o, placeholder: t('out.ndiN', { n: i + 1 }) })),
    ...st.obsOutputs.map((o, i) => ({ kind: 'obs' as const, o, placeholder: t('out.obsN', { n: i + 1 }) })),
    ...st.webOutputs.map((o, i) => ({ kind: 'web' as const, o, placeholder: t('webOut.default', { n: i + 1 }) })),
  ]
})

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
/** the CueRider CLAP plugin for REAPER (and other CLAP hosts) */
const daw = ref<PluginStatus | null>(null)
const dawError = ref('')
if (isTauri)
  tauriInvoke<PluginStatus>('daw_plugin_status')
    .then((p) => (daw.value = p))
    .catch(() => {})
const dawLine = computed(() => {
  const p = daw.value
  if (!p) return ''
  if (dawError.value) return dawError.value
  if (!p.available) return t('settings.dawPluginMissing')
  if (p.current) return t('settings.dawPluginOk')
  return p.installed ? t('settings.dawPluginOld') : t('settings.dawPluginNotInstalled')
})
async function installDaw() {
  installing.value = true
  dawError.value = ''
  try {
    daw.value = await tauriInvoke<PluginStatus>('daw_plugin_install')
  } catch (e) {
    dawError.value = String((e as Error)?.message ?? e)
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
type Section = 'general' | 'audio' | 'video' | 'control' | 'files'
/** names of earlier versions */
const OLD_SECTIONS: Record<string, Section> = { outputs: 'audio', playback: 'general' }
const OPEN_KEY = 'cuerider.settings.open'
function loadOpen(): Section[] {
  try {
    const v = JSON.parse(localStorage.getItem(OPEN_KEY) ?? 'null')
    if (Array.isArray(v)) return v.map((k: string) => OLD_SECTIONS[k] ?? k) as Section[]
  } catch {
    /* storage unavailable → default */
  }
  return ['audio']
}
const openSections = ref(new Set<Section>(loadOpen()))
// asked for a place: its section open (not remembered), scrolled to it
if (props.openAt === 'web') openSections.value.add('files')
onMounted(async () => {
  if (!props.openAt) return
  await nextTick()
  document.querySelector(`[data-anchor="${props.openAt}"]`)?.scrollIntoView({ block: 'start' })
})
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

    <p v-if="locked" class="locked warn small" role="status">{{ t('passcode.settingsLocked') }}</p>
    <fieldset class="settings-lock" :disabled="locked">
    <div class="settings">
      <details :open="openSections.has('general')" @toggle="onToggle('general', $event)">
        <summary>{{ t('settings.general') }}</summary>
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
          <div class="field wide">
            <label>{{ t('passcode.setting') }}</label>
            <div class="col">
              <div class="row">
                <input v-model="newPasscode" type="password" autocomplete="new-password" :placeholder="show.hasPasscode ? t('passcode.change') : t('passcode.new')" :disabled="!show.canEdit" />
                <button :disabled="!show.canEdit || !newPasscode" @click="applyPasscode(newPasscode)">{{ t('passcode.set') }}</button>
                <button v-if="show.hasPasscode" :disabled="!show.canEdit" @click="applyPasscode('')">{{ t('passcode.remove') }}</button>
              </div>
              <span class="muted small">{{ show.hasPasscode ? t('passcode.on') : t('passcode.settingHint') }}</span>
            </div>
          </div>
          <div class="field wide" v-if="Object.keys(s.templates ?? {}).length">
            <label>{{ t('tpl.title') }}</label>
            <div class="col">
              <div class="row" v-for="type in Object.keys(s.templates ?? {}) as CueType[]" :key="type">
                <span>{{ cueTypeLabel(type) }}</span>
                <button class="small-btn" :disabled="!show.canEdit" @click="show.clearTemplate(type)">{{ t('passcode.remove') }}</button>
              </div>
              <span class="muted small">{{ t('tpl.hint') }}</span>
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
          <div class="field">
            <label>{{ t('settings.goLock') }}</label>
            <div class="row"><input type="number" min="0" max="2000" step="50" v-model.number="s.goLockMs" style="width: 90px" /> ms</div>
          </div>
        </div>
      </details>

      <details :open="openSections.has('audio')" @toggle="onToggle('audio', $event)">
        <summary>{{ t('settings.audio') }}</summary>
        <div class="buses">
          <span class="th"></span>
          <span class="th"></span>
          <span class="th">{{ t('settings.busName') }}</span>
          <span class="th">{{ t('patch.title') }}</span>
          <span class="th"></span>
          <span class="th"></span>
          <template v-for="(id, i) in show.visibleBuses" :key="id">
            <input v-model="s.buses[id].enabled" type="checkbox" class="on-off" :title="t('settings.busOnTitle')" :aria-label="t('settings.busOnTitle')" />
            <span class="num mono" :class="{ off: s.buses[id].enabled === false }"><Star v-if="id === CART_BUS" :size="13" /><template v-else>{{ i + 1 }}</template></span>
            <input v-model="s.buses[id].name" class="cell-name" :class="{ off: s.buses[id].enabled === false }" :placeholder="busPlaceholder(id, i)" />
            <select v-model="s.buses[id].patchId" class="patch-pick" :class="{ off: s.buses[id].enabled === false }" :title="t('patch.busTitle')" :aria-label="t('patch.busTitle')">
              <option v-for="p in s.patches" :key="p.id" :value="p.id">{{ show.patchName(p.id) }}</option>
            </select>
            <span class="muted small bus-info">
              <span v-if="s.buses[id].enabled === false" class="warn">{{ t('settings.busOffHint') }}</span>
              <span>{{ busHint(id) }}</span>
              <button v-if="nativeOn" type="button" class="small-btn fx-btn" :class="{ has: s.buses[id].effects?.length }" @click="fxDialog = { owner: `bus:${id}`, target: s.buses[id], title: busPlaceholder(id, i) }">
                {{ t('fx.button', { n: s.buses[id].effects?.length ?? 0 }) }}
              </button>
              <template v-if="nativeOn">
                <span v-for="line in statusOf(id)" :key="line" class="mono">{{ line }}</span>
              </template>
            </span>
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
            <span v-else></span>
          </template>
        </div>
        <div class="row adds">
          <button type="button" class="small-btn add-web" :disabled="!show.canAddBus" @click="show.addBus()"><Plus :size="13" /> {{ t('settings.addBus') }}</button>
        </div>
        <p class="muted small">{{ t('settings.busAudioHint') }}</p>
        <div class="buses patches">
          <span class="th"></span>
          <span class="th"></span>
          <span class="th">{{ t('patch.title') }}</span>
          <span class="th">{{ t('settings.busDevice') }}</span>
          <span class="th"></span>
          <span class="th"></span>
          <template v-for="(p, i) in s.patches" :key="p.id">
            <button
              type="button"
              class="icon expand"
              :class="{ open: openPatch === p.id }"
              :aria-expanded="openPatch === p.id"
              :title="t('patch.routing')"
              :aria-label="t('patch.routing')"
              @click="openPatch = openPatch === p.id ? null : p.id"
            >
              <ChevronRight :size="14" />
            </button>
            <span class="num mono">{{ i + 1 }}</span>
            <input v-model="p.name" class="cell-name" :placeholder="t('patch.n', { n: i + 1 })" />
            <div class="native-dev">
              <DevicePicker v-if="nativeOn" native :bus="dawKey(p)" v-model="p.nativeDevice" />
              <DevicePicker v-else-if="supportsSink" v-model="p.deviceId" />
              <span v-else class="muted small">—</span>
              <select class="chan" :title="t('patch.outputsTitle')" :value="p.outputs" @change="setOutputs(p, Number(($event.target as HTMLSelectElement).value))">
                <option v-for="n in OUTPUT_COUNTS" :key="n" :value="n">{{ t('patch.outputsN', { n }) }}</option>
              </select>
            </div>
            <span class="muted small bus-info">
              <span>{{ patchUsers(p) }}</span>
              <span class="mono">{{ routeSummary(p) }}</span>
            </span>
            <button v-if="s.patches.length > 1" type="button" class="icon remove" :title="t('patch.remove')" :aria-label="t('patch.remove')" @click="show.removePatch(p.id)">
              <Trash2 :size="14" />
            </button>
            <span v-else></span>
            <div v-if="openPatch === p.id" class="patch-matrix">
              <MatrixEditor
                :model-value="patchGrid(p)"
                :row-labels="patchRows(p)"
                :col-labels="patchCols(p)"
                :corner="t('patch.corner')"
                @update:model-value="setPatchGrid(p, $event)"
              />
              <span class="muted small">{{ t('patch.routingHint') }}</span>
            </div>
          </template>
        </div>
        <div class="row adds">
          <button type="button" class="small-btn add-web" @click="addPatch"><Plus :size="13" /> {{ t('patch.add') }}</button>
        </div>
        <p v-if="!supportsSink && !nativeOn" class="muted small">{{ t('settings.noSink') }}</p>
        <p class="muted small">{{ t('patch.hint') }}</p>
        <div v-if="nativeOn" class="buses patches inputs">
          <span class="th"></span>
          <span class="th"></span>
          <span class="th">{{ t('input.title') }}</span>
          <span class="th">{{ t('input.device') }}</span>
          <span class="th"></span>
          <span class="th"></span>
          <template v-for="(inp, i) in s.inputs" :key="inp.id">
            <input type="checkbox" class="on-off" :checked="inp.enabled !== false" :title="t('input.onTitle')" :aria-label="t('input.onTitle')" @change="inp.enabled = ($event.target as HTMLInputElement).checked ? undefined : false" />
            <span class="num mono">{{ i + 1 }}</span>
            <input v-model="inp.name" class="cell-name" :placeholder="t('input.n', { n: i + 1 })" />
            <div class="native-dev" :class="{ off: inp.enabled === false }">
              <DevicePicker native input v-model="inp.device" />
              <select class="chan" :title="t('input.channels')" :value="inputRouteValue(inp)" @change="setInputRoute(inp, ($event.target as HTMLSelectElement).value)">
                <option v-for="o in inputRouteOptions(inp)" :key="o.value" :value="o.value">{{ o.label }}</option>
              </select>
            </div>
            <span class="muted small bus-info">
              <span class="in-meter" role="meter" :aria-label="t('mic.level')" aria-valuemin="0" aria-valuemax="100" :aria-valuenow="Math.round(inputMeter(inp))"><span :style="{ width: inputMeter(inp) + '%' }"></span></span>
              <span class="mono">{{ inputStatus(inp) }}</span>
              <button type="button" class="small-btn fx-btn" :class="{ has: inp.effects?.length }" @click="fxDialog = { owner: `input:${inp.id}`, target: inp, title: show.inputName(inp.id) }">
                {{ t('fx.button', { n: inp.effects?.length ?? 0 }) }}
              </button>
            </span>
            <button type="button" class="icon remove" :title="t('input.remove')" :aria-label="t('input.remove')" @click="show.removeInput(inp.id)">
              <Trash2 :size="14" />
            </button>
          </template>
        </div>
        <div v-if="nativeOn" class="row adds">
          <button type="button" class="small-btn add-web" @click="show.addInput()"><Plus :size="13" /> {{ t('input.add') }}</button>
        </div>
        <p v-if="nativeOn" class="muted small">{{ t('input.hint') }}</p>
        <div v-if="isTauri && daw" class="row plugin">
          <span class="small" :class="daw.current ? 'ok' : 'muted'">{{ dawLine }}</span>
          <button v-if="daw.available && !daw.current" type="button" class="small-btn" :disabled="installing" @click="installDaw">
            {{ daw.installed ? t('settings.dawPluginUpdate') : t('settings.dawPluginInstall') }}
          </button>
        </div>
        <label v-if="nativeOn" class="check small">
          <input type="checkbox" :checked="s.alignBuses !== false" @change="s.alignBuses = ($event.target as HTMLInputElement).checked ? undefined : false" />
          {{ t('fx.alignBuses') }}
        </label>
        <div v-if="nativeOn" class="clap-plugins">
          <div class="row">
            <span class="small">{{ t('fx.clapTitle') }}:</span>
            <span class="small muted">{{ fx.scanning ? t('fx.scanning') : fx.scanned ? t('fx.found', { n: fx.plugins.length }) : '' }}</span>
            <button type="button" class="small-btn" :disabled="fx.scanning" @click="scanPlugins(true)">{{ t('fx.rescan') }}</button>
          </div>
          <div class="row">
            <span class="small muted">{{ t('fx.extraPaths') }}</span>
            <input class="paths" :value="fx.extraPaths.join('; ')" :placeholder="t('fx.extraPathsPh')" @change="setExtraPaths(($event.target as HTMLInputElement).value.split(';').map((x) => x.trim()))" />
          </div>
          <p v-for="e in fx.scanErrors" :key="e.path" class="warn small mono">{{ e.path }}: {{ e.error }}</p>
          <div class="row">
            <span class="small">{{ t('fx.presetsTitle') }}:</span>
            <button type="button" class="small-btn" @click="exportFxPresets">{{ t('fx.presetsExport') }}</button>
            <button type="button" class="small-btn" @click="importFxPresets">{{ t('fx.presetsImport') }}</button>
            <span v-if="presetNote" class="small muted">{{ presetNote }}</span>
          </div>
          <p class="muted small">{{ t('fx.clapHint') }}</p>
        </div>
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
            <select v-model="s.audition.patchId" class="patch-pick" :title="t('patch.busTitle')" :aria-label="t('patch.busTitle')">
              <option v-for="p in s.patches" :key="p.id" :value="p.id">{{ show.patchName(p.id) }}</option>
            </select>
            <input type="range" min="-40" max="10" step="0.5" v-model.number="s.audition.volume" @dblclick="s.audition.volume = 0" />
            <span class="mono small">{{ s.audition.volume.toFixed(1) }} dB</span>
          </div>
          <span v-if="nativeOn && statusOf('audition').length" class="muted small mono">{{ statusOf('audition').join(' · ') }}</span>
          <span class="muted small">{{ t('audition.hint') }}</span>
        </div>
        <div class="fields">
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
        </div>
      </details>

      <details :open="openSections.has('video')" @toggle="onToggle('video', $event)">
        <summary>{{ t('settings.video') }}</summary>
        <div class="buses vbuses">
          <span class="th"></span>
          <span class="th">{{ t('settings.busKind') }}</span>
          <span class="th">{{ t('settings.busName') }}</span>
          <span class="th">{{ t('settings.busDetails') }}</span>
          <span class="th"></span>
          <span class="th"></span>
          <template v-for="r in videoRows" :key="r.o.id">
            <input type="checkbox" class="on-off" :checked="r.o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="r.o.enabled = ($event.target as HTMLInputElement).checked" />
            <span class="kind" :class="{ off: r.o.enabled === false }">{{ t(`settings.kind.${r.kind}`) }}</span>
            <input v-model="r.o.name" class="cell-name" :class="{ off: r.o.enabled === false }" :placeholder="r.placeholder" :aria-label="t('settings.outputName')" />
            <div class="details" :class="{ off: r.o.enabled === false }">
              <span v-if="r.kind === 'window'" class="muted small">{{ t('settings.windowHint') }}</span>
              <template v-else-if="r.kind === 'ndi' || r.kind === 'obs'">
                <select :value="`${(r.o as NdiOutput).width}x${(r.o as NdiOutput).height}`" :aria-label="t('settings.ndiSize')" @change="setNdiSize(r.o as NdiOutput, ($event.target as HTMLSelectElement).value)">
                  <option v-for="[w, h] in NDI_SIZES" :key="w" :value="`${w}x${h}`">{{ w }}×{{ h }}</option>
                </select>
                <select v-model.number="(r.o as NdiOutput).fps" :aria-label="t('settings.ndiFps')">
                  <option v-for="f in r.kind === 'ndi' ? NDI_RATES : [25, 30, 50, 60]" :key="f" :value="f">{{ f === 29 ? '29.97' : f === 59 ? '59.94' : f }} fps</option>
                </select>
              </template>
              <template v-else-if="webUrl(r.o.id)">
                <code class="url">{{ webUrl(r.o.id) }}</code>
                <button class="small-btn" @click="copyUrl(r.o.id)">{{ copied === r.o.id ? t('settings.copied') : t('settings.copy') }}</button>
              </template>
              <span v-else class="muted small">{{ t('settings.desktopOnly') }}</span>
            </div>
            <span class="muted small bus-info">
              <template v-if="r.kind === 'ndi'">
                <span><span class="dot" :class="{ on: !!ndiState(r.o.id)?.receivers }"></span> <span :class="ndiState(r.o.id)?.receivers ? 'ok' : ''">{{ ndiLabel(r.o.id) }}</span></span>
              </template>
              <template v-else-if="r.kind === 'web' && webUrl(r.o.id)">
                <span><span class="dot" :class="{ on: webConnected(r.o.id) }"></span> <span :class="webConnected(r.o.id) ? 'ok' : ''">{{ webConnected(r.o.id) ? t('settings.connected') : t('settings.notConnected') }}</span></span>
              </template>
              <span v-if="r.o.enabled === false" class="warn">{{ t('settings.outputOffHint') }}</span>
            </span>
            <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeOutput')" :aria-label="t('settings.removeOutput')" @click="show.removeVideoOutput(r.o.id)">
              <Trash2 :size="14" />
            </button>
          </template>
        </div>
        <div class="row adds">
          <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addWindowOutput()"><Plus :size="13" /> {{ t('settings.addWindow') }}</button>
          <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addNdiOutput()"><Plus :size="13" /> {{ t('settings.addNdi') }}</button>
          <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addObsOutput()"><Plus :size="13" /> {{ t('settings.addObs') }}</button>
          <button type="button" class="small-btn add-web" @click="show.addWebOutput()"><Plus :size="13" /> {{ t('settings.addWebOutput') }}</button>
        </div>
        <span v-if="isTauri && ndiRuntime && s.ndiOutputs.length" class="warn small">{{ ndiRuntime }}</span>
        <div v-if="isTauri && plugin && s.obsOutputs.length" class="row plugin">
          <span class="small" :class="plugin.current ? 'ok' : 'muted'">{{ pluginLine }}</span>
          <button v-if="plugin.available && !plugin.current" type="button" class="small-btn" :disabled="installing" @click="installPlugin">
            {{ plugin.installed ? t('settings.obsPluginUpdate') : t('settings.obsPluginInstall') }}
          </button>
        </div>
        <details class="hints">
          <summary class="muted small">{{ t('settings.busHelp') }}</summary>
          <p class="muted small">{{ t('settings.webHint') }}</p>
          <p v-if="isTauri" class="muted small">{{ t('settings.ndiHint') }}</p>
          <p v-if="isTauri" class="muted small">{{ t('settings.obsHint') }}</p>
        </details>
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
            <label>{{ t('remote.title') }}</label>
            <div class="col">
              <div class="row">
                <label class="check"><input type="checkbox" v-model="remoteConfig.enabled" :disabled="!isTauri" /> {{ t('remote.enable') }}</label>
                <span class="muted">{{ t('settings.port') }}</span>
                <input type="number" min="1024" max="65535" v-model.lazy.number="remoteConfig.port" style="width: 90px" :disabled="!isTauri" />
                <select v-if="remoteHosts.length > 1" v-model="remoteHost" :aria-label="t('remote.address')">
                  <option value="">{{ remoteHosts[0] }}</option>
                  <option v-for="h in remoteHosts.slice(1)" :key="h" :value="h">{{ h }}</option>
                </select>
              </div>
              <div v-if="remote && remoteConfig.enabled" class="row">
                <span class="dot" :class="{ on: remote.running }"></span>
                <span class="small" :class="remote.running ? 'ok' : 'muted'">
                  {{ remote.running ? t('remote.running', { n: remote.clients.length }) : remoteError || t('settings.oscOff') }}
                </span>
              </div>
              <div v-if="remoteConfig.keys.length" class="rkeys">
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
              <div v-if="qrKey && remoteConfig.enabled" class="rqr">
                <div class="rqr-code" v-html="qrSvg"></div>
                <div class="col">
                  <span class="mono small rqr-link">{{ qrLink }}</span>
                  <span class="muted small">{{ t('remote.qrHint') }}</span>
                </div>
              </div>
              <div class="row">
                <button class="small-btn" :disabled="!isTauri" @click="addKey"><Plus :size="14" /> {{ t('remote.addKey') }}</button>
              </div>
              <span class="muted small">{{ isTauri ? t('remote.hint') : t('settings.desktopOnly') }}</span>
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
              <div v-if="s.midi.enabled && s.midi.msc" class="row">
                <label class="check"><input type="checkbox" v-model="s.midi.msc.enabled" /> {{ t('settings.mscIn') }}</label>
                <span class="muted small">{{ t('midiOut.mscDevice') }}</span>
                <input type="number" min="0" max="127" v-model.number="s.midi.msc.device" style="width: 64px" :aria-label="t('midiOut.mscDevice')" />
              </div>
              <span v-if="s.midi.enabled && s.midi.msc?.enabled" class="muted small">{{ t('settings.mscInHint') }}</span>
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
          <div class="field">
            <label>{{ t('settings.timecode') }}</label>
            <div class="col">
              <div class="row">
                <label class="check"><input type="checkbox" v-model="s.timecode.enabled" :disabled="s.timecode.source === 'mtc' && !midiState.supported" /> {{ t('settings.timecodeEnable') }}</label>
                <select v-model="s.timecode.source" :aria-label="t('settings.timecodeSource')">
                  <option value="mtc">MTC (MIDI)</option>
                  <option value="ltc" :disabled="!isTauri">{{ t('settings.timecodeLtc') }}</option>
                </select>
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
                <select v-model.number="s.timecode.fps" :title="t('settings.timecodeRate')" :aria-label="t('settings.timecodeRate')">
                  <option v-for="r in TC_RATES" :key="r" :value="r">{{ r === 29.97 ? t('tc.rateDf') : `${r} fps` }}</option>
                </select>
              </div>
              <span class="muted small">
                <template v-if="s.timecode.enabled && timecodeState.text">
                  <span class="mono">{{ timecodeState.text }}</span> · {{ timecodeState.running ? t('settings.timecodeRunning') : t('settings.timecodeStopped') }}
                </template>
                <template v-else-if="s.timecode.enabled">{{ s.timecode.source === 'ltc' ? t('settings.timecodeWaitingLtc') : t('settings.timecodeWaiting') }}</template>
                <template v-else>{{ t('settings.timecodeHint') }}</template>
              </span>
            </div>
          </div>
        </div>
      </details>

      <details v-if="isTauri" :open="openSections.has('files')" @toggle="onToggle('files', $event)">
        <summary>{{ t('settings.filesSection') }}</summary>
        <div class="backups">
        <div class="col">
          <strong>{{ t('settings.showFiles') }}</strong>
          <span class="muted small">{{ t('settings.showFilesHint') }}</span>
        </div>
        <button @click="emit('open', 'relink')" :disabled="!show.missingFiles.size">{{ t('relink.open') }}</button>
        <button @click="emit('open', 'collect')">{{ t('collect.open') }}</button>
        </div>
        <div class="backups">
        <div class="col">
          <strong>{{ t('settings.backups') }}</strong>
          <span class="muted small">{{ t('settings.backupsHint') }}</span>
        </div>
        <button @click="openBackups">{{ t('settings.openBackups') }}</button>
        </div>
        <WebMediaSettings />
      </details>

      <p class="muted small footer-note">
        {{ isTauri ? t('settings.footerDesktop') : t('settings.footerBrowser') }}
        {{ t('settings.footerSaved') }}
      </p>
    </div>
    </fieldset>
    <template #actions>
      <button class="primary" @click="emit('close')">{{ t('common.close') }}</button>
    </template>
  </Modal>
  <Modal v-if="fxDialog" :title="t('fx.dialogTitle', { name: fxDialog.title })" :width="680" @close="fxDialog = null">
    <EffectsChain :owner="fxDialog.owner" :target="fxDialog.target" />
    <p class="muted small">{{ fxDialog.owner.startsWith('bus:') ? t('fx.busHint') : t('fx.inputHint') }}</p>
  </Modal>
</template>

<style scoped>
.settings-lock {
  border: 0;
  margin: 0;
  padding: 0;
  min-width: 0;
}
.locked {
  margin: 0 0 8px;
}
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
.audition-row .native-dev,
.audition-row .patch-pick {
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
/* buses (audio and video): switch, number / kind, name, device / details, state, delete */
.buses {
  display: grid;
  grid-template-columns: 16px 22px 170px 320px minmax(0, 1fr) 28px;
  gap: 8px 10px;
  align-items: center;
}
.vbuses {
  grid-template-columns: 16px 64px 170px 320px minmax(0, 1fr) 28px;
}
.fx-btn {
  align-self: flex-start;
  padding: 1px 8px;
}
.fx-btn.has {
  color: var(--accent);
  border-color: var(--accent);
}
.clap-plugins {
  display: flex;
  flex-direction: column;
  gap: 4px;
  margin: 8px 0;
}
.clap-plugins .paths {
  flex: 1;
  min-width: 0;
}
.in-meter {
  display: block;
  width: 120px;
  height: 5px;
  border-radius: 3px;
  background: var(--bg-2);
  overflow: hidden;
}
.in-meter span {
  display: block;
  height: 100%;
  background: var(--go);
}
.patch-pick {
  width: 100%;
  min-width: 0;
}
.patches {
  margin-top: 14px;
  padding-top: 12px;
  border-top: 1px solid var(--line);
}
.patches .expand {
  padding: 0;
  color: var(--text-3);
  transition: transform var(--t-fast);
}
.patches .expand.open {
  transform: rotate(90deg);
}
.patch-matrix {
  grid-column: 1 / -1;
  display: flex;
  flex-direction: column;
  gap: 6px;
  padding: 4px 0 8px 48px;
  min-width: 0;
}
.buses .remove {

  justify-self: end;
  padding: 4px;
  color: var(--text-3);
}
.buses .remove:hover:not(:disabled) {
  color: var(--warn);
}
.cell-name {
  min-width: 0;
  width: 100%;
}
.kind {
  font-size: 11px;
  color: var(--text-2);
}
.details {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
  flex-wrap: wrap;
}
.details .url {
  min-width: 0;
  flex: 1;
}
.adds {
  margin-top: 10px;
  flex-wrap: wrap;
}
/* help under the video buses: a plain link-like toggle, not a section */
details.hints {
  margin-top: 10px;
  border: none;
  background: none;
}
details.hints > summary {
  padding: 0;
  font-size: 12px;
  font-weight: 400;
  text-transform: none;
  letter-spacing: 0;
  border: none;
  color: var(--text-3);
}
details.hints > :not(summary) {
  margin: 6px 0 0;
}
/* narrow window: state under the device */
@media (max-width: 780px) {
  .buses,
  .vbuses {
    grid-template-columns: 16px 22px minmax(0, 1fr) 28px;
  }
  .vbuses {
    grid-template-columns: 16px 56px minmax(0, 1fr) 28px;
  }
  .buses .th:nth-child(4),
  .buses .th:nth-child(5) {
    display: none;
  }
  .buses .native-dev,
  .buses > :deep(.picker),
  .buses .details,
  .bus-info {
    grid-column: 3 / 5;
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
/* remote control keys: name · role · link · remove */
.rkeys {
  display: grid;
  grid-template-columns: minmax(0, 1fr) 150px auto 28px;
  gap: 6px 8px;
  align-items: center;
}
.rkey-name {
  display: flex;
  align-items: center;
  gap: 8px;
  min-width: 0;
}
.rkey-name input {
  flex: 1;
  min-width: 0;
}
.rkey-actions {
  display: flex;
  gap: 4px;
}
.rkeys .remove {
  padding: 4px;
  color: var(--text-3);
}
.rkeys .remove:hover {
  color: var(--warn);
}
.rqr {
  display: flex;
  gap: 12px;
  align-items: flex-start;
}
.rqr-code {
  width: 168px;
  height: 168px;
  flex-shrink: 0;
  background: #fff;
  border-radius: var(--radius);
  overflow: hidden;
}
.rqr-code :deep(svg) {
  display: block;
  width: 100%;
  height: 100%;
}
.rqr-link {
  word-break: break-all;
  user-select: all;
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
