<script setup lang="ts">
// Settings → Audio, in setup order: patches (device and routing), devices in use, buses,
// the preview output, inputs, loudness. Its statuses are polled while it is open.
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { ChevronRight, Plus, Star, Trash2 } from 'lucide-vue-next'
import { useShowStore } from '../../stores/show'
import { audioEngine } from '../../engine/audioEngine'
import type { EngineBusId } from '../../engine/audioEngine'
import { isAsioDevice, nativeAudio, type NativeDeviceStatus } from '../../engine/nativeAudio'
import { isTauri, tauriInvoke } from '../../platform'
import { t } from '../../i18n'
import { CART_BUS, FIXED_BUSES, MAX_OUTPUTS, patchOf, VIRTUAL_DEVICE, type AudioInput, type AudioPatch, type BusId, type Crosspoints } from '../../types'
import { patchChannels, routeDb, setOutputs } from '../../model/matrix'
import { gainToDb, meterFraction } from '../../utils/format'
import DevicePicker from '../DevicePicker.vue'
import MatrixEditor from '../MatrixEditor.vue'
import { busHint, busPlaceholder, type PluginStatus } from './shared'

const show = useShowStore()
// followed: the show can be replaced while the settings are open (open, undo)
const s = computed(() => show.show.settings)
const supportsSink = audioEngine().supportsDeviceSelection

// ---------- native engine: device, output channels, block size, measured latency ----------
const native = nativeAudio()
/** desktop app: buses play through the native engine (browser: the web pickers) */
const nativeOn = computed(() => native.available)
const BUFFERS = [0, 32, 64, 128, 256, 512, 1024, 2048]
const RATES = [0, 44100, 48000, 88200, 96000, 176400, 192000]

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
  return meterFraction(db) * 100
}
// statuses (open, DAW track names, devices) polled while this section is open
const timers: ReturnType<typeof setInterval>[] = []
onMounted(() => {
  if (native.available) {
    void native.refreshInputs()
    native.refreshStatus().catch(() => {})
    timers.push(setInterval(() => void native.refreshInputs(), 1000))
    timers.push(setInterval(() => native.refreshStatus().catch(() => {}), 1500))
  }
  if (isTauri)
    tauriInvoke<PluginStatus>('daw_plugin_status')
      .then((p) => (daw.value = p))
      .catch(() => {})
})
onBeforeUnmount(() => timers.forEach(clearInterval))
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

/** the CueRider CLAP plugin for REAPER (and other CLAP hosts) */
const daw = ref<PluginStatus | null>(null)
const dawError = ref('')
const installing = ref(false)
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
</script>

<template>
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
</template>
