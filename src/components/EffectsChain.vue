<script setup lang="ts">
// An effect chain (a bus's, an input's, a cue's): effects in order, each with bypass,
// remove, drag to reorder; built-in ones edited here, CLAP plugins in their own window
// and with their parameters as sliders. Desktop audio engine only.
import { computed, onBeforeUnmount, onMounted, reactive, ref, watch } from 'vue'
import { AppWindow, ChevronRight, GripVertical, Power, Search, Trash2 } from 'lucide-vue-next'
import type { FxKind, FxSlot } from '../types'
import { FX_PARAMS, MAX_FX, formatFx, fxValue, newFxSlot, type FxParamDef } from '../model/effects'
import { fx, fxGui, fxLoadPluginPreset, fxMeters, fxRefreshInfo, fxRelease, pluginPresets, scanPlugins, visibleParams, CLAP_PARAM_IS_STEPPED, type ClapParamInfo } from '../engine/effects'
import { nativeAudio } from '../engine/nativeAudio'
import { t, type MessageKey } from '../i18n'
import EqEditor from './EqEditor.vue'
import { applyPreset, deletePreset, presetsFor, savePreset, type PresetMap } from '../engine/fxPresets'
import { useShowStore } from '../stores/show'
import { useTransportStore } from '../stores/transport'

const props = defineProps<{
  /** "bus:<id>", "input:<id>", "cue:<id>" */
  owner: string
  target: { effects?: FxSlot[] }
}>()
const emit = defineEmits<{ change: [] }>()

const native = nativeAudio()
const transport = useTransportStore()
const show = useShowStore()
const list = computed(() => props.target.effects ?? [])
const expanded = reactive(new Set<string>())
const BUILTIN: Exclude<FxKind, 'clap'>[] = ['eq', 'comp', 'limiter', 'gate', 'delay']

function changed() {
  emit('change')
}

function label(s: FxSlot): string {
  return s.kind === 'clap' ? (s.clap?.name ?? 'CLAP') : t(`fx.kind.${s.kind}` as MessageKey)
}

// ---------- adding, removing, order
const vendors = computed(() => {
  const by = new Map<string, typeof fx.plugins>()
  for (const p of fx.plugins) {
    const v = p.vendor || '—'
    if (!by.has(v)) by.set(v, [])
    by.get(v)!.push(p)
  }
  return [...by.entries()]
})
function add(e: Event) {
  const sel = e.target as HTMLSelectElement
  const v = sel.value
  sel.value = ''
  if (!v || list.value.length >= MAX_FX) return
  let slot: FxSlot
  if (v.startsWith('clap:')) {
    const p = fx.plugins[Number(v.slice(5))]
    if (!p) return
    slot = newFxSlot('clap', { path: p.path, pluginId: p.id, name: p.name, vendor: p.vendor })
  } else slot = newFxSlot(v as FxKind)
  props.target.effects = [...list.value, slot]
  expanded.add(slot.id)
  changed()
}
function remove(i: number) {
  const l = [...list.value]
  l.splice(i, 1)
  props.target.effects = l
  changed()
}
function toggleBypass(s: FxSlot) {
  s.bypass = !s.bypass
  changed()
}
function toggle(s: FxSlot) {
  if (expanded.has(s.id)) expanded.delete(s.id)
  else expanded.add(s.id)
}
let dragFrom = -1
function dragStart(i: number, e: DragEvent) {
  dragFrom = i
  e.dataTransfer?.setData('text/plain', String(i))
  if (e.dataTransfer) e.dataTransfer.effectAllowed = 'move'
}
function drop(i: number) {
  if (dragFrom < 0 || dragFrom === i) return
  const l = [...list.value]
  const [m] = l.splice(dragFrom, 1)
  l.splice(i, 0, m)
  props.target.effects = l
  dragFrom = -1
  changed()
}

// ---------- presets (this computer)
const presetName = reactive<Record<string, string>>({})
/** save into the show (it travels with it) rather than on this computer */
const presetInShow = reactive<Record<string, boolean>>({})
/** the show's presets (made when the first one is saved) */
function showPresets(make = false): PresetMap | undefined {
  const st = show.show.settings
  if (!st.fxPresets && make) st.fxPresets = {}
  return st.fxPresets
}
function loadPreset(s: FxSlot, sel: HTMLSelectElement) {
  const v = sel.value
  sel.value = ''
  // one of the plugin's own
  if (v.startsWith('p:') && s.clap) {
    const p = pluginPresets(s.clap.path, s.clap.pluginId)[Number(v.slice(2))]
    if (p) void fxLoadPluginPreset(props.owner, s.id, list.value, p).catch((e) => (guiError.value = String((e as Error)?.message ?? e)))
    return
  }
  const e = presetsFor(s, showPresets())[Number(v)]
  if (!e) return
  applyPreset(s, e.p)
  if (e.where !== 'factory') {
    presetName[s.id] = e.p.name
    presetInShow[s.id] = e.where === 'show'
  }
  changed()
}
function keepPreset(s: FxSlot) {
  const n = presetName[s.id]?.trim()
  if (n) savePreset(s, n, presetInShow[s.id] ? showPresets(true) : undefined)
}
/** the name typed is one of the presets saved where the switch says */
function ownPreset(s: FxSlot): boolean {
  const n = presetName[s.id]?.trim()
  const where = presetInShow[s.id] ? 'show' : 'local'
  return !!n && presetsFor(s, showPresets()).some((e) => e.where === where && e.p.name === n)
}
function dropPreset(s: FxSlot) {
  deletePreset(s, presetName[s.id] ?? '', presetInShow[s.id] ? 'show' : 'local', showPresets())
  presetName[s.id] = ''
}
const placeLabel = (w: string) => (w === 'factory' ? t('fx.presetFactory') : w === 'show' ? t('fx.presetShow') : t('fx.presetLocal'))

// ---------- built-in parameters
function setParam(s: FxSlot, key: string, v: number) {
  s.params[key] = v
  changed()
}
const toLog = (val: number, d: FxParamDef) => (Math.log(Math.max(val, d.min) / d.min) / Math.log(d.max / d.min)) * 1000
const fromLog = (x: number, d: FxParamDef) => d.min * Math.pow(d.max / d.min, x / 1000)
function sliderValue(s: FxSlot, d: FxParamDef) {
  const v = fxValue(s, d.key)
  return d.log ? toLog(v, d) : v
}
function onSlider(s: FxSlot, d: FxParamDef, raw: number) {
  let v = d.log ? fromLog(raw, d) : raw
  v = Math.round(v / d.step) * d.step
  setParam(s, d.key, Math.round(v * 1000) / 1000)
}

// ---------- CLAP
const filter = reactive<Record<string, string>>({})
function info(s: FxSlot) {
  return fx.info[props.owner]?.[s.id]
}
function clapParams(s: FxSlot): ClapParamInfo[] {
  const f = (filter[s.id] ?? '').toLowerCase()
  const ps = visibleParams(info(s))
  return (f ? ps.filter((p) => p.name.toLowerCase().includes(f) || p.module.toLowerCase().includes(f)) : ps).slice(0, 80)
}
function clapValue(s: FxSlot, p: ClapParamInfo): number {
  const v = s.params[String(p.id)]
  return typeof v === 'number' ? v : p.value
}
function setClap(s: FxSlot, p: ClapParamInfo, v: number) {
  const val = p.flags & CLAP_PARAM_IS_STEPPED ? Math.round(v) : v
  s.params[String(p.id)] = val
  p.value = val
  changed()
}
const guiError = ref('')
async function openWindow(s: FxSlot) {
  guiError.value = ''
  try {
    await fxGui(props.owner, s.id, list.value)
  } catch (e) {
    guiError.value = String((e as Error)?.message ?? e)
  }
}

// ---------- meters (gain reduction)
const gr = ref<number[]>([])
const latency = ref<{ ms: number; compensated: boolean } | null>(null)
let meterTimer: ReturnType<typeof setInterval> | null = null
const hasGr = (s: FxSlot) => s.kind === 'comp' || s.kind === 'limiter' || s.kind === 'gate'

onMounted(() => {
  meterTimer0()
  if (!native.available) return
  if (!fx.scanned) void scanPlugins()
  if (list.value.some((s) => s.kind === 'clap')) void fxRefreshInfo(props.owner)
  // one request at a time: a slow answer does not let them pile up
  let asking = false
  meterTimer = setInterval(async () => {
    if (!list.value.length || asking) return
    asking = true
    const m = await fxMeters([props.owner])
      .then((all) => all[props.owner])
      .finally(() => (asking = false))
    // the Web Audio engine's (its list has no CLAP slots: spread back over the chain)
    const web = transport.webFxGr(props.owner)
    let wi = 0
    const webAll = list.value.map((s) => (s.kind === 'clap' ? 0 : (web[wi++] ?? 0)))
    gr.value = list.value.map((_, i) => Math.max(m?.gr[i] ?? 0, webAll[i] ?? 0))
    latency.value = m && m.latencyMs > 0.05 ? { ms: m.latencyMs, compensated: m.compensated } : null
  }, 120)
})
watch(
  () => props.owner,
  (now, before) => {
    if (before?.startsWith('cue:')) fxRelease(before)
    gr.value = []
    if (list.value.some((s) => s.kind === 'clap')) void fxRefreshInfo(now)
  },
)
/** in the browser (no desktop engine): the Web Audio engine's meters only */
function meterTimer0() {
  if (native.available) return
  meterTimer = setInterval(() => {
    const web = transport.webFxGr(props.owner)
    let wi = 0
    gr.value = list.value.map((s) => (s.kind === 'clap' ? 0 : (web[wi++] ?? 0)))
  }, 120)
}
onBeforeUnmount(() => {
  if (meterTimer) clearInterval(meterTimer)
  // a cue's editor instances (opened for its windows) are let go
  if (props.owner.startsWith('cue:')) fxRelease(props.owner)
})
</script>

<template>
  <div class="fx-chain">
    <p v-if="!native.available" class="muted small">{{ t('fx.desktopOnly') }}</p>
    <ol v-if="list.length" class="slots">
      <li v-for="(s, i) in list" :key="s.id" class="slot" :class="{ bypass: s.bypass }" @dragover.prevent @drop.prevent="drop(i)">
        <div class="head">
          <span class="grip" draggable="true" :title="t('fx.drag')" @dragstart="dragStart(i, $event)"><GripVertical :size="14" /></span>
          <button type="button" class="icon pwr" :class="{ off: s.bypass }" :aria-pressed="!s.bypass" :title="s.bypass ? t('fx.bypassed') : t('fx.active')" @click="toggleBypass(s)">
            <Power :size="13" />
          </button>
          <button type="button" class="name" :aria-expanded="expanded.has(s.id)" @click="toggle(s)">
            <ChevronRight :size="13" class="chev" :class="{ open: expanded.has(s.id) }" />
            {{ label(s) }}
            <span v-if="s.kind === 'clap' && s.clap?.vendor" class="muted small">· {{ s.clap.vendor }}</span>
          </button>
          <span v-if="hasGr(s)" class="gr" :title="t('fx.gr')">
            <span class="bar"><span :style="{ width: Math.min(100, (gr[i] ?? 0) * 5) + '%' }"></span></span>
            <span class="mono small">-{{ (gr[i] ?? 0).toFixed(1) }}</span>
          </span>
          <span v-else></span>
          <button v-if="s.kind === 'clap'" type="button" class="icon" :title="t('fx.openWindow')" :aria-label="t('fx.openWindow')" :disabled="!native.available" @click="openWindow(s)">
            <AppWindow :size="14" />
          </button>
          <span v-else></span>
          <button type="button" class="icon remove" :title="t('fx.remove')" :aria-label="t('fx.remove')" @click="remove(i)"><Trash2 :size="14" /></button>
        </div>
        <div v-if="expanded.has(s.id)" class="body">
          <div class="presets">
            <select :aria-label="t('fx.presets')" @change="loadPreset(s, ($event.target as HTMLSelectElement))">
              <option value="">{{ t('fx.presets') }}</option>
              <option v-for="(e, pi) in presetsFor(s, showPresets())" :key="pi" :value="pi">{{ e.where === 'factory' ? t(e.p.name as MessageKey) : e.p.name }} · {{ placeLabel(e.where) }}</option>
              <optgroup v-if="s.clap && pluginPresets(s.clap.path, s.clap.pluginId).length" :label="t('fx.presetPlugin')">
                <option v-for="(p, pi) in pluginPresets(s.clap.path, s.clap.pluginId)" :key="'p' + pi" :value="'p:' + pi">{{ p.name }}</option>
              </optgroup>
            </select>
            <input v-model="presetName[s.id]" :placeholder="t('fx.presetName')" @keydown.enter="keepPreset(s)" />
            <label class="check small" :title="t('fx.presetInShowHint')"><input type="checkbox" v-model="presetInShow[s.id]" /> {{ t('fx.presetInShow') }}</label>
            <button type="button" class="small-btn" :disabled="!presetName[s.id]?.trim()" @click="keepPreset(s)">{{ t('fx.presetSave') }}</button>
            <button v-if="ownPreset(s)" type="button" class="small-btn" @click="dropPreset(s)">{{ t('fx.presetDelete') }}</button>
          </div>
          <EqEditor v-if="s.kind === 'eq'" :slot="s" @change="changed" />
          <div v-else-if="s.kind !== 'clap'" class="params">
            <template v-for="d in FX_PARAMS[s.kind]" :key="d.key">
              <label>{{ t(`fx.p.${d.key}` as MessageKey) }}</label>
              <input v-if="d.unit === 'on'" type="checkbox" :checked="fxValue(s, d.key) >= 0.5" @change="setParam(s, d.key, ($event.target as HTMLInputElement).checked ? 1 : 0)" />
              <input
                v-else
                type="range"
                :min="d.log ? 0 : d.min"
                :max="d.log ? 1000 : d.max"
                :step="d.log ? 1 : d.step"
                :value="sliderValue(s, d)"
                @input="onSlider(s, d, Number(($event.target as HTMLInputElement).value))"
                @dblclick="setParam(s, d.key, d.def)"
              />
              <span class="val mono">{{ d.unit === 'on' ? '' : formatFx(fxValue(s, d.key), d.unit) }}</span>
            </template>
          </div>
          <div v-else class="clap">
            <p class="muted small">
              <template v-if="info(s)">{{ t('fx.clapRunning', { n: visibleParams(info(s)).length, ms: ((info(s)!.latency / 48000) * 1000).toFixed(1) }) }}</template>
              <template v-else>{{ t('fx.clapIdle') }}</template>
            </p>
            <p class="muted small mono path">{{ s.clap?.path }}</p>
            <!-- a plugin may have hundreds of parameters: closed until asked for -->
            <details v-if="info(s)" class="clap-params">
              <summary>{{ t('fx.clapParams', { n: visibleParams(info(s)).length }) }}</summary>
              <div class="filter">
                <Search :size="13" />
                <input v-model="filter[s.id]" :placeholder="t('fx.filterParams')" />
              </div>
              <div class="params">
                <template v-for="p in clapParams(s)" :key="p.id">
                  <label :title="p.module ? `${p.module}/${p.name}` : p.name">{{ p.name }}</label>
                  <input
                    type="range"
                    :min="p.min"
                    :max="p.max"
                    :step="p.flags & CLAP_PARAM_IS_STEPPED ? 1 : (p.max - p.min) / 1000"
                    :value="clapValue(s, p)"
                    @input="setClap(s, p, Number(($event.target as HTMLInputElement).value))"
                    @dblclick="setClap(s, p, p.default)"
                  />
                  <span class="val mono">{{ Number(clapValue(s, p).toFixed(3)) }}</span>
                </template>
              </div>
            </details>
            <p v-if="guiError" class="warn small">{{ guiError }}</p>
          </div>
        </div>
      </li>
    </ol>
    <p v-else class="muted small">{{ t('fx.none') }}</p>
    <p v-if="latency" class="muted small">{{ latency.compensated ? t('fx.latencyCompensated', { ms: latency.ms.toFixed(1) }) : owner.startsWith('bus:') ? t('fx.latencyBus', { ms: latency.ms.toFixed(1) }) : t('fx.latencyLive', { ms: latency.ms.toFixed(1) }) }}</p>
    <div class="adds">
      <select class="add" :disabled="list.length >= MAX_FX" :aria-label="t('fx.add')" @change="add">
        <option value="">{{ t('fx.add') }}</option>
        <optgroup :label="t('fx.builtin')">
          <option v-for="k in BUILTIN" :key="k" :value="k">{{ t(`fx.kind.${k}` as MessageKey) }}</option>
        </optgroup>
        <optgroup v-for="[vendor, ps] in vendors" :key="vendor" :label="vendor">
          <option v-for="p in ps" :key="p.path + p.id" :value="'clap:' + fx.plugins.indexOf(p)">{{ p.name }} ({{ p.format === 'vst3' ? 'VST3' : 'CLAP' }})</option>
        </optgroup>
      </select>
      <span v-if="fx.scanning" class="muted small">{{ t('fx.scanning') }}</span>
      <span v-else-if="native.available && fx.scanned && !fx.plugins.length" class="muted small">{{ t('fx.noPlugins') }}</span>
      <span v-if="native.available && !fx.hostIncluded && fx.scanned" class="warn small">{{ t('fx.noHost') }}</span>
    </div>
  </div>
</template>

<style scoped>
.fx-chain {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.slots {
  list-style: none;
  margin: 0;
  padding: 0;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.slot {
  border: 1px solid var(--line);
  border-radius: 6px;
  background: var(--bg-2);
}
.slot.bypass .name {
  color: var(--text-3);
  text-decoration: line-through;
}
.head {
  display: grid;
  grid-template-columns: 16px 26px minmax(0, 1fr) auto 26px 26px;
  gap: 6px;
  align-items: center;
  padding: 3px 6px;
}
.grip {
  cursor: grab;
  color: var(--text-3);
  display: flex;
}
.pwr {
  color: var(--go);
}
.pwr.off {
  color: var(--text-3);
}
.name {
  display: flex;
  align-items: center;
  gap: 4px;
  min-width: 0;
  text-align: left;
  background: none;
  border: none;
  padding: 2px 0;
  color: var(--text);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
.chev {
  transition: transform var(--t-fast, 0.12s);
  flex: none;
}
.chev.open {
  transform: rotate(90deg);
}
.gr {
  display: flex;
  align-items: center;
  gap: 4px;
}
.gr .bar {
  width: 60px;
  height: 5px;
  border-radius: 3px;
  background: var(--bg-3);
  overflow: hidden;
  display: block;
}
.gr .bar span {
  display: block;
  height: 100%;
  background: var(--warn);
  float: right;
}
.remove {
  color: var(--text-3);
}
.remove:hover {
  color: var(--warn);
}
.body {
  padding: 6px 10px 10px 30px;
  border-top: 1px solid var(--line);
}
.presets {
  display: flex;
  gap: 6px;
  align-items: center;
  margin-bottom: 8px;
  flex-wrap: wrap;
}
.presets select {
  max-width: 180px;
}
.presets input {
  width: 130px;
}
.params {
  display: grid;
  grid-template-columns: 130px minmax(80px, 1fr) 80px;
  gap: 4px 10px;
  align-items: center;
  font-size: 12px;
}
.params label {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.val {
  font-size: 11px;
  color: var(--text-2);
}
.clap .path {
  word-break: break-all;
}
.clap-params {
  margin-top: 6px;
}
.clap-params > summary {
  cursor: pointer;
  font-size: 12px;
  color: var(--text-2);
  user-select: none;
}
.clap-params > summary:hover {
  color: var(--text);
}
.clap-params[open] > summary {
  margin-bottom: 4px;
}
.filter {
  display: flex;
  align-items: center;
  gap: 6px;
  margin: 4px 0 8px;
}
.filter input {
  flex: 1;
  min-width: 0;
}
.adds {
  display: flex;
  align-items: center;
  gap: 8px;
  flex-wrap: wrap;
}
.add {
  max-width: 260px;
}
</style>
