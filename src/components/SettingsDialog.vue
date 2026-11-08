<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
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

import { isAsioDevice, nativeAudio, type NativeDeviceStatus } from '../engine/nativeAudio'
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
// statuses (open, DAW track names) while the Audio section is open
const inputTimer = setInterval(() => {
  if (native.available && openSections.value.has('audio')) void native.refreshInputs()
}, 1000)
onBeforeUnmount(() => clearInterval(inputTimer))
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
// OSC / remote statuses while Control is open, the devices' while Audio is
const oscTimer = setInterval(() => {
  if (openSections.value.has('control')) refreshOsc()
  if (nativeOn.value && openSections.value.has('audio')) native.refreshStatus().catch(() => {})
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

// ---------- accordion: every section closed when the settings open, one open at a time ----------
type Section = 'general' | 'audio' | 'effects' | 'video' | 'control' | 'files'
const openSections = ref(new Set<Section>())
// what earlier versions remembered: no longer used
try {
  localStorage.removeItem('cuerider.settings.open')
} catch {
  /* storage unavailable */
}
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
  // one section at a time: opening one closes the others
  if (isOpen) openSections.value = new Set([sec])
  else openSections.value.delete(sec)
}

// ---------- what a section shows from the app, asked for when it opens (not at every open
// of the settings): statuses polled above, and the plugin / video facts once ----------
const asked = new Set<Section>()
function onSectionOpen(sec: Section) {
  if (sec === 'audio') {
    if (native.available) void native.refreshInputs()
    if (nativeOn.value) native.refreshStatus().catch(() => {})
  }
  if (sec === 'control') void refreshOsc()
  if (!isTauri || asked.has(sec)) return
  asked.add(sec)
  if (sec === 'audio')
    tauriInvoke<PluginStatus>('daw_plugin_status')
      .then((p) => (daw.value = p))
      .catch(() => {})
  if (sec === 'video') {
    tauriInvoke<string>('video_ndi_runtime')
      .then((e) => (ndiRuntime.value = e))
      .catch(() => {})
    tauriInvoke<PluginStatus>('obs_plugin_status')
      .then((p) => (plugin.value = p))
      .catch(() => {})
    tauriInvoke<string>('video_hardware')
      .then((name) => (gpu.value = name))
      .catch(() => (gpu.value = ''))
  }
}
watch(openSections, (now, before) => {
  for (const sec of now) if (!before?.has(sec)) onSectionOpen(sec)
}, { immediate: true, deep: true })
</script>

<template>
  <Modal :title="t('settings.title')" :width="880" tall @close="emit('close')">
    <template #head>
      <label class="lang">
        <span class="muted">{{ t('settings.language') }}</span>
        <select v-model="localePref">
          <option value="auto">{{ t('settings.languageAuto', { lang: systemLangName }) }}</option>
          <option value="it">Italiano</option>
          <option value="en">English</option>
        </select>
        <span class="pc-tag">{{ t('settings.thisComputer') }}</span>
      </label>
    </template>

    <p v-if="locked" class="locked warn small" role="status">{{ t('passcode.settingsLocked') }}</p>
    <fieldset class="settings-lock" :disabled="locked">
    <div class="settings">
      <!-- ================= General ================= -->
      <details :open="openSections.has('general')" @toggle="onToggle('general', $event)">
        <summary>{{ t('settings.general') }}</summary>
        <div class="sec">
          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.playback') }}</h4>
            <div class="srow">
              <span class="srow-label">{{ t('insp.transition') }}</span>
              <div class="srow-control">
                <select v-model="s.transition">
                  <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
                </select>
                <template v-if="s.transition === 'crossfade' || s.transition === 'fadeout'">
                  <span class="sublabel">{{ t('settings.duration') }}</span>
                  <TimeInput v-model="s.transitionTime" />
                </template>
              </div>
              <p class="srow-hint">{{ t('settings.transitionHint') }}</p>
            </div>
            <div class="srow">
              <span class="srow-label">{{ t('settings.goLock') }}</span>
              <div class="srow-control">
                <input class="num-input" type="number" min="0" max="2000" step="50" v-model.number="s.goLockMs" :aria-label="t('settings.goLock')" />
                <span class="unit">ms</span>
              </div>
              <p class="srow-hint">{{ t('settings.goLockHint') }}</p>
            </div>
            <label class="srow">
              <span class="srow-label">{{ t('settings.doubleClick') }}</span>
              <span class="srow-control"><input type="checkbox" v-model="s.goOnDoubleClick" /> <span>{{ t('settings.goOnDoubleClick') }}</span></span>
              <span class="srow-hint">{{ t('settings.goOnDoubleClickHint') }}</span>
            </label>
            <div class="srow">
              <span class="srow-label">{{ t('settings.panicFade') }}</span>
              <div class="srow-control"><TimeInput v-model="s.panicFade" /></div>
              <p class="srow-hint">{{ t('settings.panicHint') }}</p>
            </div>
            <label class="srow">
              <span class="srow-label">{{ t('settings.afterPlay') }}</span>
              <span class="srow-control"><input type="checkbox" v-model="s.autoRemovePlayed" /> <span>{{ t('settings.autoRemove') }}</span></span>
            </label>
          </section>

          <section v-if="Object.keys(s.templates ?? {}).length" class="group">
            <h4 class="group-head">{{ t('tpl.title') }}</h4>
            <p class="group-hint">{{ t('tpl.hint') }}</p>
            <div v-for="type in Object.keys(s.templates ?? {}) as CueType[]" :key="type" class="srow">
              <span class="srow-label">{{ cueTypeLabel(type) }}</span>
              <div class="srow-control">
                <button :disabled="!show.canEdit" @click="show.clearTemplate(type)">{{ t('tpl.remove') }}</button>
              </div>
            </div>
          </section>

          <!-- last: it locks this very dialog -->
          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.protection') }}</h4>
            <div class="srow">
              <span class="srow-label">{{ t('passcode.setting') }}</span>
              <div class="srow-control">
                <input v-model="newPasscode" type="password" autocomplete="new-password" :placeholder="show.hasPasscode ? t('passcode.change') : t('passcode.new')" :disabled="!show.canEdit" />
                <button :disabled="!show.canEdit || !newPasscode" @click="applyPasscode(newPasscode)">{{ t('passcode.set') }}</button>
                <button v-if="show.hasPasscode" :disabled="!show.canEdit" @click="applyPasscode('')">{{ t('passcode.remove') }}</button>
              </div>
              <p class="srow-hint">{{ show.hasPasscode ? t('passcode.on') : t('passcode.settingHint') }}</p>
            </div>
          </section>
        </div>
      </details>

      <!-- ================= Audio: in setup order ================= -->
      <details :open="openSections.has('audio')" @toggle="onToggle('audio', $event)">
        <summary>{{ t('settings.audio') }}</summary>
        <div class="sec">
          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.patches') }}</h4>
            <p class="group-hint">{{ t('patch.hint') }}</p>
            <div class="tbl tbl-patch">
              <span class="th"></span>
              <span class="th">#</span>
              <span class="th">{{ t('settings.busName') }}</span>
              <span class="th">{{ t('settings.busDevice') }}</span>
              <span class="th">{{ t('patch.usedBy') }}</span>
              <span class="th"></span>
              <div v-for="(p, i) in s.patches" :key="p.id" class="tr">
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
                <span v-else class="row-end"></span>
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
              </div>
            </div>
            <div class="adds">
              <button type="button" class="small-btn add-web" @click="addPatch"><Plus :size="13" /> {{ t('patch.add') }}</button>
            </div>
            <p v-if="!supportsSink && !nativeOn" class="srow-hint">{{ t('settings.noSink') }}</p>
            <div v-if="isTauri && daw" class="notice" :class="daw.current ? 'ok' : ''">
              <span>{{ dawLine }}</span>
              <button v-if="daw.available && !daw.current" type="button" class="small-btn" :disabled="installing" @click="installDaw">
                {{ daw.installed ? t('settings.dawPluginUpdate') : t('settings.dawPluginInstall') }}
              </button>
            </div>
          </section>

          <section v-if="nativeOn && deviceRows.length" class="group">
            <h4 class="group-head">{{ t('settings.devicesInUse') }}</h4>
            <div class="tbl tbl-dev">
              <span class="th">{{ t('settings.device') }}</span>
              <span class="th">{{ t('settings.rate') }}</span>
              <span class="th">{{ t('settings.buffer') }}</span>
              <span class="th">{{ t('settings.status') }}</span>
              <template v-for="d in deviceRows" :key="d.device + d.ok">
                <div class="dev-name">
                  <span class="host mono">{{ d.host }}</span>
                  <span class="col">
                    <span class="name" :class="{ warn: !d.ok }">{{ deviceLabel(d) }}</span>
                    <span class="muted small">{{ d.buses.filter((b) => b !== 'audition' || s.audition.enabled).map(busLabel).join(', ') }}</span>
                  </span>
                </div>
                <select v-if="isAsioDevice(d)" :title="t('settings.rateHint')" :value="rateOf(d.device)" @change="setRate(d.device, Number(($event.target as HTMLSelectElement).value))">
                  <option v-for="r in RATES" :key="r" :value="r">{{ r ? t('settings.rateKhz', { n: r / 1000 }) : t('settings.rateDefault') }}</option>
                </select>
                <span v-else class="muted small">{{ d.ok ? t('settings.rateFixed', { n: d.rate / 1000 }) : '—' }}</span>
                <select v-if="isAsioDevice(d)" :title="t('settings.bufferHint')" :value="bufferOf(d.device)" @change="setBuffer(d.device, Number(($event.target as HTMLSelectElement).value))">
                  <option v-for="b in BUFFERS" :key="b" :value="b">{{ b ? t('settings.bufferFrames', { n: b }) : t('settings.bufferDefault') }}</option>
                </select>
                <span v-else class="muted small">{{ d.ok ? t('settings.bufferFixed', { n: d.bufferFrames }) : '—' }}</span>
                <span class="muted small mono dev-status">
                  <template v-if="d.ok">
                    <span>{{ t('settings.deviceSpec', { rate: d.rate / 1000, ch: d.channels }) }}</span>
                    <span>{{ t('settings.deviceBlock', { frames: d.bufferFrames, ms: ((d.bufferFrames / d.rate) * 1000).toFixed(1) }) }}</span>
                    <span>{{ t('settings.outLatency', { out: d.latencyMs.toFixed(1) }) }}</span>
                  </template>
                  <span v-else class="warn">{{ t('settings.deviceError', { error: d.error }) }}</span>
                </span>
              </template>
            </div>
          </section>

          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.buses') }}</h4>
            <div class="tbl tbl-bus">
              <span class="th"></span>
              <span class="th">#</span>
              <span class="th">{{ t('settings.busName') }}</span>
              <span class="th">{{ t('patch.title') }}</span>
              <span class="th">{{ t('settings.status') }}</span>
              <span class="th"></span>
              <div v-for="(id, i) in show.visibleBuses" :key="id" class="tr">
                <input v-model="s.buses[id].enabled" type="checkbox" class="on-off" :title="t('settings.busOnTitle')" :aria-label="t('settings.busOnTitle')" />
                <span class="num mono" :class="{ off: s.buses[id].enabled === false }"><Star v-if="id === CART_BUS" :size="13" /><template v-else>{{ i + 1 }}</template></span>
                <input v-model="s.buses[id].name" class="cell-name" :class="{ off: s.buses[id].enabled === false }" :placeholder="busPlaceholder(id, i)" />
                <select v-model="s.buses[id].patchId" class="patch-pick" :class="{ off: s.buses[id].enabled === false }" :title="t('patch.busTitle')" :aria-label="t('patch.busTitle')">
                  <option v-for="p in s.patches" :key="p.id" :value="p.id">{{ show.patchName(p.id) }}</option>
                </select>
                <span class="muted small bus-info">
                  <span v-if="s.buses[id].enabled === false" class="warn">{{ t('settings.busOffHint') }}</span>
                  <span>{{ busHint(id) }}</span>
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
                <span v-else class="row-end"></span>
              </div>
            </div>
            <div class="adds">
              <button type="button" class="small-btn add-web" :disabled="!show.canAddBus" @click="show.addBus()"><Plus :size="13" /> {{ t('settings.addBus') }}</button>
            </div>
          </section>

          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.audition') }}</h4>
            <p class="group-hint">{{ t('audition.hint') }}</p>
            <label class="srow">
              <span class="srow-label">{{ t('settings.on') }}</span>
              <span class="srow-control"><input type="checkbox" v-model="s.audition.enabled" /> <span>{{ t('audition.enable') }}</span></span>
            </label>
            <template v-if="s.audition.enabled">
              <div class="srow">
                <span class="srow-label">{{ t('patch.title') }}</span>
                <div class="srow-control">
                  <select v-model="s.audition.patchId" :title="t('patch.busTitle')" :aria-label="t('patch.busTitle')">
                    <option v-for="p in s.patches" :key="p.id" :value="p.id">{{ show.patchName(p.id) }}</option>
                  </select>
                </div>
              </div>
              <div class="srow">
                <span class="srow-label">{{ t('settings.volume') }}</span>
                <div class="srow-control">
                  <input class="vol-range" type="range" min="-40" max="10" step="0.5" v-model.number="s.audition.volume" :aria-label="t('settings.volume')" @dblclick="s.audition.volume = 0" />
                  <span class="unit mono">{{ s.audition.volume.toFixed(1) }} dB</span>
                </div>
              </div>
            </template>
            <div v-if="nativeOn && statusOf('audition').length" class="srow">
              <span class="srow-label">{{ t('settings.status') }}</span>
              <div class="srow-control">
                <span class="status">
                  <span class="dot" :class="{ on: native.info.status.find((x) => x.buses.includes('audition'))?.ok !== false }"></span>
                  <span class="mono">{{ statusOf('audition').join(' · ') }}</span>
                </span>
              </div>
            </div>
          </section>

          <section v-if="nativeOn" class="group">
            <h4 class="group-head">{{ t('input.title') }}</h4>
            <p class="group-hint">{{ t('input.hint') }}</p>
            <div class="tbl tbl-in">
              <span class="th"></span>
              <span class="th">#</span>
              <span class="th">{{ t('settings.busName') }}</span>
              <span class="th">{{ t('input.device') }}</span>
              <span class="th">{{ t('settings.status') }}</span>
              <span class="th"></span>
              <div v-for="(inp, i) in s.inputs" :key="inp.id" class="tr">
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
                </span>
                <button type="button" class="icon remove" :title="t('input.remove')" :aria-label="t('input.remove')" @click="show.removeInput(inp.id)">
                  <Trash2 :size="14" />
                </button>
              </div>
            </div>
            <div class="adds">
              <button type="button" class="small-btn add-web" @click="show.addInput()"><Plus :size="13" /> {{ t('input.add') }}</button>
            </div>
          </section>

          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.loudness') }}</h4>
            <p class="group-hint">{{ t('settings.loudnessHint') }}</p>
            <div class="srow">
              <span class="srow-label">{{ t('settings.loudnessTarget') }}</span>
              <div class="srow-control">
                <input class="num-input" type="number" min="-40" max="-5" step="0.5" v-model.number="s.loudnessTarget" :aria-label="t('settings.loudnessTarget')" />
                <span class="unit">LUFS</span>
              </div>
            </div>
            <label v-if="isTauri" class="srow">
              <span class="srow-label">{{ t('settings.loudnessAnalyzeLabel') }}</span>
              <span class="srow-control">
                <input type="checkbox" :checked="s.loudnessAuto || s.loudnessAutoNormalize" :disabled="s.loudnessAutoNormalize" @change="s.loudnessAuto = ($event.target as HTMLInputElement).checked" />
                <span>{{ t('settings.loudnessAuto') }}</span>
              </span>
              <span v-if="s.loudnessAutoNormalize" class="srow-hint">{{ t('settings.loudnessAutoLocked') }}</span>
            </label>
            <label v-if="isTauri" class="srow">
              <span class="srow-label">{{ t('settings.loudnessNormalizeLabel') }}</span>
              <span class="srow-control"><input type="checkbox" v-model="s.loudnessAutoNormalize" /> <span>{{ t('settings.loudnessAutoNormalize') }}</span></span>
              <span v-if="s.loudnessAutoNormalize" class="srow-hint">{{ t('settings.loudnessAutoNormalizeHint') }}</span>
            </label>
          </section>

          <details class="help">
            <summary>{{ t('settings.howItWorks') }}</summary>
            <p>{{ t('settings.busAudioHint') }}</p>
            <p v-if="nativeOn">{{ t('input.help') }}</p>
            <p>{{ t('settings.loudnessAutoNormalizeHelp') }}</p>
          </details>
        </div>
      </details>

      <!-- ================= Effects ================= -->
      <details v-if="nativeOn" :open="openSections.has('effects')" @toggle="onToggle('effects', $event)">
        <summary>{{ t('settings.effects') }}</summary>
        <div class="sec">
          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.chains') }}</h4>
            <!-- the same dialogs as the FX buttons in Audio -->
            <div v-for="(id, i) in show.visibleBuses" :key="id" class="srow">
              <span class="srow-label">{{ s.buses[id].name || busPlaceholder(id, i) }}</span>
              <div class="srow-control">
                <button type="button" class="fx-btn" :class="{ has: s.buses[id].effects?.length }" @click="fxDialog = { owner: `bus:${id}`, target: s.buses[id], title: busPlaceholder(id, i) }">
                  {{ t('fx.button', { n: s.buses[id].effects?.length ?? 0 }) }}
                </button>
              </div>
            </div>
            <div v-for="inp in s.inputs" :key="inp.id" class="srow">
              <span class="srow-label">{{ show.inputName(inp.id) }}</span>
              <div class="srow-control">
                <button type="button" class="fx-btn" :class="{ has: inp.effects?.length }" @click="fxDialog = { owner: `input:${inp.id}`, target: inp, title: show.inputName(inp.id) }">
                  {{ t('fx.button', { n: inp.effects?.length ?? 0 }) }}
                </button>
              </div>
            </div>
            <label class="srow">
              <span class="srow-label">{{ t('fx.alignBusesLabel') }}</span>
              <span class="srow-control">
                <input type="checkbox" :checked="s.alignBuses !== false" @change="s.alignBuses = ($event.target as HTMLInputElement).checked ? undefined : false" />
                <span>{{ t('fx.alignBuses') }}</span>
              </span>
            </label>
          </section>

          <section class="group">
            <h4 class="group-head">{{ t('fx.clapTitle') }} <span class="pc-tag">{{ t('settings.thisComputer') }}</span></h4>
            <p class="group-hint">{{ t('fx.clapHint') }}</p>
            <div class="srow">
              <span class="srow-label">{{ t('settings.status') }}</span>
              <div class="srow-control">
                <span class="status">
                  <span class="dot" :class="{ on: !fx.scanning && fx.scanned && fx.plugins.length > 0 }"></span>
                  <span>{{ fx.scanning ? t('fx.scanning') : fx.scanned ? t('fx.found', { n: fx.plugins.length }) : t('fx.notScanned') }}</span>
                </span>
                <button type="button" :disabled="fx.scanning" @click="scanPlugins(true)">{{ t('fx.rescan') }}</button>
              </div>
            </div>
            <div class="srow">
              <span class="srow-label">{{ t('fx.extraPaths') }}</span>
              <div class="srow-control">
                <input class="paths" :value="fx.extraPaths.join('; ')" :placeholder="t('fx.extraPathsPh')" :aria-label="t('fx.extraPaths')" @change="setExtraPaths(($event.target as HTMLInputElement).value.split(';').map((x) => x.trim()))" />
                <details v-if="fx.scanErrors.length" class="hints scan-errors">
                  <summary class="warn small">{{ t('fx.scanErrors', { n: fx.scanErrors.length }) }}</summary>
                  <p v-for="e in fx.scanErrors" :key="e.path" class="warn small mono">{{ e.path }}: {{ e.error }}</p>
                </details>
              </div>
            </div>
            <div class="srow">
              <span class="srow-label">{{ t('fx.presetsTitle') }}</span>
              <div class="srow-control">
                <button type="button" @click="exportFxPresets">{{ t('fx.presetsExport') }}</button>
                <button type="button" @click="importFxPresets">{{ t('fx.presetsImport') }}</button>
                <span v-if="presetNote" class="small muted">{{ presetNote }}</span>
              </div>
            </div>
          </section>
        </div>
      </details>

      <!-- ================= Video ================= -->
      <details :open="openSections.has('video')" @toggle="onToggle('video', $event)">
        <summary>{{ t('settings.video') }}</summary>
        <div class="sec">
          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.videoOutputs') }}</h4>
            <div class="tbl tbl-video">
              <span class="th"></span>
              <span class="th">{{ t('settings.busKind') }}</span>
              <span class="th">{{ t('settings.busName') }}</span>
              <span class="th">{{ t('settings.busDetails') }}</span>
              <span class="th">{{ t('settings.status') }}</span>
              <span class="th"></span>
              <div v-for="r in videoRows" :key="r.o.id" class="tr">
                <input type="checkbox" class="on-off" :checked="r.o.enabled !== false" :title="t('settings.outputOnTitle')" :aria-label="t('settings.outputOnTitle')" @change="r.o.enabled = ($event.target as HTMLInputElement).checked" />
                <span class="kind" :class="{ off: r.o.enabled === false }">{{ t(`settings.kind.${r.kind}`) }}</span>
                <input v-model="r.o.name" class="cell-name" :class="{ off: r.o.enabled === false }" :placeholder="r.placeholder" :aria-label="t('settings.outputName')" />
                <div class="details" :class="{ off: r.o.enabled === false }">
                  <span v-if="r.kind === 'window'"></span>
                  <template v-else-if="r.kind === 'ndi' || r.kind === 'obs'">
                    <select :value="`${(r.o as NdiOutput).width}x${(r.o as NdiOutput).height}`" :aria-label="t('settings.ndiSize')" @change="setNdiSize(r.o as NdiOutput, ($event.target as HTMLSelectElement).value)">
                      <option v-for="[w, h] in NDI_SIZES" :key="w" :value="`${w}x${h}`">{{ w }}×{{ h }}</option>
                    </select>
                    <select v-model.number="(r.o as NdiOutput).fps" :aria-label="t('settings.ndiFps')">
                      <option v-for="f in r.kind === 'ndi' ? NDI_RATES : [25, 30, 50, 60]" :key="f" :value="f">{{ f === 29 ? '29.97' : f === 59 ? '59.94' : f }} fps</option>
                    </select>
                  </template>
                  <template v-else-if="webUrl(r.o.id)">
                    <code class="url" :title="webUrl(r.o.id)">{{ webUrl(r.o.id) }}</code>
                    <button class="small-btn" @click="copyUrl(r.o.id)">{{ copied === r.o.id ? t('settings.copied') : t('settings.copy') }}</button>
                  </template>
                  <span v-else class="muted small">{{ t('settings.desktopOnly') }}</span>
                </div>
                <span class="muted small bus-info">
                  <span v-if="r.kind === 'window'">{{ t('settings.windowHint') }}</span>
                  <template v-else-if="r.kind === 'ndi'">
                    <span class="status"><span class="dot" :class="{ on: !!ndiState(r.o.id)?.receivers }"></span><span>{{ ndiLabel(r.o.id) }}</span></span>
                  </template>
                  <template v-else-if="r.kind === 'web' && webUrl(r.o.id)">
                    <span class="status"><span class="dot" :class="{ on: webConnected(r.o.id) }"></span><span>{{ webConnected(r.o.id) ? t('settings.connected') : t('settings.notConnected') }}</span></span>
                  </template>
                  <span v-if="r.o.enabled === false" class="warn">{{ t('settings.outputOffHint') }}</span>
                </span>
                <button type="button" class="icon remove" :disabled="show.videoOutputs.length <= 1" :title="t('settings.removeOutput')" :aria-label="t('settings.removeOutput')" @click="show.removeVideoOutput(r.o.id)">
                  <Trash2 :size="14" />
                </button>
              </div>
            </div>
            <div class="adds">
              <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addWindowOutput()"><Plus :size="13" /> {{ t('settings.addWindow') }}</button>
              <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addNdiOutput()"><Plus :size="13" /> {{ t('settings.addNdi') }}</button>
              <button v-if="isTauri" type="button" class="small-btn add-web" @click="show.addObsOutput()"><Plus :size="13" /> {{ t('settings.addObs') }}</button>
              <button type="button" class="small-btn add-web" @click="show.addWebOutput()"><Plus :size="13" /> {{ t('settings.addWebOutput') }}</button>
              <button type="button" class="small-btn push-right" @click="identify">{{ t('settings.identify') }}</button>
            </div>
            <div v-if="isTauri && ndiRuntime && s.ndiOutputs.length" class="notice warn"><span>{{ ndiRuntime }}</span></div>
            <div v-if="isTauri && plugin && s.obsOutputs.length" class="notice" :class="plugin.current ? 'ok' : ''">
              <span>{{ pluginLine }}</span>
              <button v-if="plugin.available && !plugin.current" type="button" class="small-btn" :disabled="installing" @click="installPlugin">
                {{ plugin.installed ? t('settings.obsPluginUpdate') : t('settings.obsPluginInstall') }}
              </button>
            </div>
          </section>

          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.defaults') }}</h4>
            <div class="srow">
              <span class="srow-label">{{ t('settings.videoTarget') }}</span>
              <div class="srow-control">
                <select v-model="s.videoTarget" :aria-label="t('settings.videoTarget')">
                  <option v-for="o in show.videoOutputs" :key="o.id" :value="o.id">{{ o.label }}</option>
                </select>
              </div>
              <p class="srow-hint">{{ t('settings.videoTargetHint') }}</p>
            </div>
            <div class="srow">
              <span class="srow-label">{{ t('settings.videoBus') }}</span>
              <div class="srow-control">
                <BusSelect
                  v-model="s.videoBus"
                  :auto-label="isWebTarget(s.videoTarget, s) ? t('insp.outputAutoObs') : t('insp.outputAuto')"
                  :embed-label="isWebTarget(s.videoTarget, s) ? t('insp.outputEmbed') : undefined"
                />
              </div>
              <p class="srow-hint">{{ t('settings.videoBusHint') }}</p>
            </div>
          </section>

          <section v-if="isTauri" class="group">
            <h4 class="group-head">{{ t('settings.grp.advanced') }}</h4>
            <label class="srow">
              <span class="srow-label">{{ t('settings.videoDecode') }}</span>
              <span class="srow-control"><input type="checkbox" v-model="s.videoHardwareDecode" /> <span>{{ t('settings.videoHardware') }}</span></span>
              <span class="srow-hint">{{ t('settings.videoHardwareHint') }}</span>
            </label>
            <div v-if="gpu !== null" class="srow">
              <span class="srow-label">{{ t('settings.status') }}</span>
              <div class="srow-control">
                <span class="status">
                  <span class="dot" :class="{ on: !!gpu }"></span>
                  <span>{{ gpu ? t('settings.videoHardwareGpu', { gpu }) : t('settings.videoHardwareNone') }}</span>
                </span>
              </div>
            </div>
          </section>

          <details class="help">
            <summary>{{ t('settings.howItWorks') }}</summary>
            <p>{{ t('settings.webHint') }}</p>
            <p v-if="isTauri">{{ t('settings.ndiHint') }}</p>
            <p v-if="isTauri">{{ t('settings.obsHint') }}</p>
            <p>{{ t('settings.busAudioHint') }}</p>
            <p v-if="isTauri">{{ t('settings.videoHardwareHelp') }}</p>
          </details>
        </div>
      </details>

      <!-- ================= Control: one group per protocol ================= -->
      <details :open="openSections.has('control')" @toggle="onToggle('control', $event)">
        <summary>{{ t('settings.control') }}</summary>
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
                <label class="check"><input type="checkbox" v-model="s.midi.msc.enabled" /> {{ t('settings.mscIn') }}</label>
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
      </details>

      <!-- ================= Files and media ================= -->
      <details v-if="isTauri" :open="openSections.has('files')" @toggle="onToggle('files', $event)">
        <summary>{{ t('settings.filesSection') }}</summary>
        <div class="sec">
          <section class="group">
            <h4 class="group-head">{{ t('settings.grp.showFiles') }}</h4>
            <div class="srow">
              <span class="srow-label">{{ t('settings.showFiles') }}</span>
              <div class="srow-control">
                <button @click="emit('open', 'relink')" :disabled="!show.missingFiles.size">{{ t('relink.open') }}</button>
                <button @click="emit('open', 'collect')">{{ t('collect.open') }}</button>
              </div>
              <p class="srow-hint">{{ t('settings.showFilesHint') }}</p>
            </div>
            <div class="srow">
              <span class="srow-label">{{ t('settings.backups') }}</span>
              <div class="srow-control">
                <button @click="openBackups">{{ t('settings.openBackups') }}</button>
              </div>
              <p class="srow-hint">{{ t('settings.backupsHint') }}</p>
            </div>
          </section>
          <!-- mounted while the section is open: it checks the tools, the cache and the sign-ins -->
          <WebMediaSettings v-if="openSections.has('files')" />
        </div>
      </details>
    </div>
    </fieldset>
    <template #actions>
      <span class="muted small foot-note">{{ isTauri ? t('settings.footerSaved') : t('settings.footerBrowser') + ' ' + t('settings.footerSaved') }}</span>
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
/* the content keeps clear of the frame: padding, whatever margins its own parts set */
details {
  border: 1px solid var(--line);
  border-radius: 8px;
  background: var(--bg);
  padding: 0 14px;
}
summary {
  cursor: pointer;
  padding: 8px 14px;
  margin: 0 -14px;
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
.bus-info {
  display: flex;
  flex-direction: column;
  gap: 2px;
  min-width: 0;
  line-height: 1.35;
  overflow-wrap: anywhere;
}
/* devices in use: host, name and the buses on it */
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
  border-radius: 4px;
  background: var(--bg-2);
  color: var(--text-2);
}
.dev-status {
  display: flex;
  flex-direction: column;
  gap: 2px;
  line-height: 1.35;
}
.fx-btn {
  align-self: flex-start;
}
.fx-btn.has {
  color: var(--accent);
  border-color: var(--accent);
}
.paths {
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
.tbl .expand {
  padding: 0;
  color: var(--text-3);
  transition: transform var(--t-fast);
}
.tbl .expand.open {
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
.tbl .remove {
  justify-self: end;
  padding: 4px;
  color: var(--text-3);
}
.tbl .remove:hover:not(:disabled) {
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
/* plugin scan errors: a plain toggle under the folders field, not a section */
details.hints {
  flex-basis: 100%;
  border: none;
  background: none;
  padding: 0;
}
details.hints > summary {
  padding: 0;
  margin: 0;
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
details.scan-errors > summary {
  color: var(--warn, #e0a030);
}
.th {
  font-size: 11px;
  color: var(--text-3);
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
.num {
  width: 16px;
  text-align: center;
  color: var(--text-3);
}
.vol-range {
  width: 140px;
}
.foot-note {
  margin-right: auto;
  align-self: center;
  line-height: 1.3;
  max-width: 70ch;
}
.check {
  display: flex;
  align-items: center;
  gap: 6px;
}
.url {
  font-family: var(--mono);
  font-size: 12px;
  background: var(--bg-2);
  border-radius: 4px;
  padding: 3px 6px;
  user-select: all;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
  flex: 1;
  min-width: 0;
  max-width: 100%;
}
.midi-ws {
  display: grid;
  grid-template-columns: auto 1fr auto auto;
  gap: 4px 8px;
  align-items: center;
  width: 100%;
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
.col {
  display: flex;
  flex-direction: column;
  gap: 4px;
  align-items: flex-start;
}
.small {
  font-size: 11px;
}
.small-btn {
  font-size: 12px;
  padding: 3px 8px;
}
</style>

<!-- layout primitives, not scoped: WebMediaSettings renders inside .settings and uses them too -->
<style>
.settings {
  --ctl-h: 30px;
  --ctl-h-sm: 24px;
  --col-switch: 20px;
  --col-num: 24px;
  --col-name: minmax(120px, 180px);
  --col-main: minmax(200px, 2fr);
  --col-state: minmax(140px, 1fr);
  --col-act: 28px;
}
/* one wrapper per section: groups apart by a gap, never by a rule */
.settings > details > .sec {
  display: flex;
  flex-direction: column;
  gap: 20px;
  padding: 12px 0 14px;
  container: sec / inline-size;
}
.settings .group {
  display: flex;
  flex-direction: column;
  gap: 4px;
  min-width: 0;
}
.settings .group-head {
  display: flex;
  align-items: center;
  gap: 8px;
  margin: 0 0 2px;
  /* the modal root is .insp: drop its h4 rule, groups are apart by a gap only */
  border-top: 0;
  padding-top: 0;
  font-size: 11px;
  font-weight: 600;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
}
.settings .group-sub {
  margin: 10px 0 0;
  font-size: 11px;
  font-weight: 600;
  color: var(--text-3);
}
.settings .group-hint {
  margin: 0 0 4px;
  font-size: 11px;
  color: var(--text-3);
}
/* kept on this computer, not in the show (the header's language too) */
.settings .pc-tag,
.lang > .pc-tag {
  font-size: 10px;
  font-weight: 500;
  text-transform: none;
  letter-spacing: 0;
  padding: 1px 6px;
  border-radius: 8px;
  background: var(--bg-3);
  color: var(--text-2);
}
/* a setting: label column, control column, one-line hint under the control */
.settings .srow {
  display: grid;
  grid-template-columns: 180px minmax(0, 1fr);
  column-gap: 16px;
  align-items: start;
  min-height: var(--ctl-h);
  padding: 3px 0;
}
.settings .srow.full {
  grid-template-columns: minmax(0, 1fr);
}
.settings .srow-label {
  font-size: 12px;
  line-height: var(--ctl-h);
  color: var(--text-2);
}
.settings .srow-control {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
  min-width: 0;
  min-height: var(--ctl-h);
}
.settings .srow-control > :is(input:not([type='checkbox']):not([type='range']), select, button) {
  height: var(--ctl-h);
  box-sizing: border-box;
}
.settings .srow-control > select {
  max-width: min(100%, 280px);
}
.settings .srow-hint {
  grid-column: 2;
  font-size: 11px;
  color: var(--text-3);
  margin: 0;
}
.settings .srow.full .srow-hint {
  grid-column: 1;
}
.settings label.srow {
  cursor: pointer;
}
.settings .sublabel {
  font-size: 12px;
  color: var(--text-2);
}
.settings .num-input {
  width: 88px;
  text-align: right;
}
.settings .unit {
  font-size: 11px;
  color: var(--text-3);
  margin-left: -2px;
}
.settings .status {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  font-size: 12px;
  color: var(--text-2);
}
.settings .status .dot {
  width: 8px;
  height: 8px;
  border-radius: 50%;
  background: var(--text-3);
}
.settings .status .dot.on {
  background: var(--go);
}
.settings .status .dot.on + span {
  color: var(--go);
}
.settings .notice {
  display: flex;
  align-items: center;
  gap: 10px;
  padding: 6px 10px;
  border-radius: var(--radius);
  background: var(--bg-2);
  border-left: 3px solid var(--text-3);
  font-size: 12px;
}
.settings .notice.ok {
  border-left-color: var(--go);
}
.settings .notice.warn {
  border-left-color: var(--warn);
  color: var(--warn);
  font-size: 12px;
}
.settings .notice > span {
  flex: 1;
  min-width: 0;
}
.settings .ok {
  color: var(--go);
}
.settings .warn {
  color: var(--warn);
}
/* tables: patches, buses, inputs, video outputs, devices in use */
.settings .tbl {
  display: grid;
  gap: 6px 10px;
  align-items: center;
}
.settings .tbl-bus,
.settings .tbl-patch,
.settings .tbl-in {
  grid-template-columns: var(--col-switch) var(--col-num) var(--col-name) var(--col-main) var(--col-state) var(--col-act);
}
.settings .tbl-video {
  grid-template-columns: var(--col-switch) 56px var(--col-name) var(--col-main) var(--col-state) var(--col-act);
}
.settings .tbl-dev {
  grid-template-columns: minmax(0, 2fr) 150px 150px minmax(0, 1fr);
}
.settings .tbl > .tr {
  display: grid;
  grid-template-columns: subgrid;
  grid-column: 1 / -1;
  gap: 6px 10px;
  align-items: center;
}
.settings .tbl .th {
  font-size: 11px;
  color: var(--text-3);
}
.settings .tbl .small-btn,
.settings .rkeys .small-btn,
.settings .midi-ws .small-btn {
  height: var(--ctl-h-sm);
  padding: 0 8px;
  font-size: 12px;
}
.settings .adds {
  display: flex;
  gap: 8px;
  flex-wrap: wrap;
  margin-top: 6px;
}
.settings .adds .push-right {
  margin-left: auto;
}
/* "How it works": long text at the end of a section, a plain toggle */
.settings details.help {
  border: 0;
  background: none;
  padding: 0;
}
.settings details.help > summary,
.settings details.help[open] > summary {
  padding: 0;
  margin: 0;
  border: 0;
  font-size: 12px;
  font-weight: 400;
  text-transform: none;
  letter-spacing: 0;
  color: var(--text-3);
}
.settings details.help > p {
  margin: 6px 0 0;
  font-size: 11px;
  color: var(--text-3);
}
/* narrow section: labels over controls, state under the device */
@container sec (max-width: 760px) {
  .settings .srow {
    grid-template-columns: minmax(0, 1fr);
    row-gap: 4px;
  }
  .settings .srow-hint {
    grid-column: 1;
  }
  .settings .srow-label {
    line-height: 1.4;
  }
  .settings .tbl-bus,
  .settings .tbl-patch,
  .settings .tbl-in {
    grid-template-columns: var(--col-switch) var(--col-num) minmax(0, 1fr) var(--col-act);
  }
  .settings .tbl-video {
    grid-template-columns: var(--col-switch) 56px minmax(0, 1fr) var(--col-act);
  }
  .settings .tbl .th:nth-child(4),
  .settings .tbl .th:nth-child(5) {
    display: none;
  }
  .settings .tbl .native-dev,
  .settings .tbl .details,
  .settings .tbl .bus-info,
  .settings .tbl .patch-pick {
    grid-column: 3 / 5;
  }
  /* remove stays on the name line */
  .settings .tbl .tr > .remove,
  .settings .tbl .tr > .row-end {
    grid-row: 1;
    grid-column: 4;
  }
  .settings .tbl-dev {
    grid-template-columns: minmax(0, 1fr) 130px 130px;
  }
  .settings .tbl-dev .th:nth-child(4) {
    display: none;
  }
  .settings .tbl-dev .dev-status {
    grid-column: 1 / -1;
  }
}
</style>
