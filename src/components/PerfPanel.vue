<script setup lang="ts">
/**
 * Performance: a floating panel (not modal: the show goes on with it open) with the load
 * of the process, the audio engine (each output stream), the video buses and this window.
 * The engine keeps cumulative counters; shown here as the change over the last second.
 */
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { Activity, X } from 'lucide-vue-next'
import { useShowStore } from '../stores/show'
import { isTauri, tauriInvoke } from '../platform'
import { t } from '../i18n'

const emit = defineEmits<{ close: [] }>()
const show = useShowStore()

interface DevicePerf {
  device: string
  name: string
  host: string
  rate: number
  bufferFrames: number
  buses: string[]
  calls: number
  busyNs: number
  budgetNs: number
  peak: number
  late: number
}
interface BusPerf {
  id: string
  kind: 'window' | 'ndi' | 'obs'
  frames: number
  drawNs: number
  peakUs: number
  late: number
  layers: number
}
interface Stats {
  atMs: number
  process: { cpuNs: number; cpus: number; workingSet: number; private: number }
  audio: { devices: DevicePerf[]; voices: number; prepared: number; underruns: number; decoders: number }
  video: { buses: BusPerf[]; decoders: number; hardwareDecoders: number }
}

const prev = ref<Stats | null>(null)
const now = ref<Stats | null>(null)
const error = ref('')

// ---------- this window: frames per second, long blocks of the UI thread, JS memory ----------
const uiFps = ref(0)
const longTasks = ref(0)
const longTasksTotal = ref(0)
let frames = 0
let raf = 0
const countFrame = () => {
  frames++
  raf = requestAnimationFrame(countFrame)
}
let observer: PerformanceObserver | null = null
const heapMb = ref<number | null>(null)

async function poll() {
  uiFps.value = frames
  frames = 0
  longTasksTotal.value += longTasks.value
  const mem = (performance as Performance & { memory?: { usedJSHeapSize: number } }).memory
  heapMb.value = mem ? mem.usedJSHeapSize / 1048576 : null
  if (!isTauri) return
  try {
    const s = await tauriInvoke<Stats>('perf_stats')
    prev.value = now.value
    now.value = s
    error.value = ''
  } catch (e) {
    error.value = String((e as Error)?.message ?? e)
  }
}
let timer: ReturnType<typeof setInterval> | null = null
let longThisSecond = 0
onMounted(() => {
  raf = requestAnimationFrame(countFrame)
  try {
    observer = new PerformanceObserver((list) => (longThisSecond += list.getEntries().length))
    observer.observe({ type: 'longtask', buffered: false })
  } catch {
    observer = null
  }
  void poll()
  timer = setInterval(() => {
    longTasks.value = longThisSecond
    longThisSecond = 0
    void poll()
  }, 1000)
})
onBeforeUnmount(() => {
  cancelAnimationFrame(raf)
  observer?.disconnect()
  if (timer) clearInterval(timer)
})

// ---------- figures over the last second ----------
const dt = computed(() => (prev.value && now.value ? Math.max(0.001, (now.value.atMs - prev.value.atMs) / 1000) : 0))
const cpu = computed(() => {
  if (!prev.value || !now.value || !dt.value) return null
  const used = (now.value.process.cpuNs - prev.value.process.cpuNs) / 1e9 / dt.value
  return { total: used / now.value.process.cpus, cores: used }
})
const devices = computed(() =>
  (now.value?.audio.devices ?? []).map((d) => {
    const p = prev.value?.audio.devices.find((x) => x.device === d.device && x.name === d.name)
    const busy = p ? d.busyNs - p.busyNs : 0
    const budget = p ? d.budgetNs - p.budgetNs : 0
    return {
      key: d.device + d.name,
      name: show.virtualDeviceName(d.device) ?? d.name,
      host: d.host,
      format: `${d.rate / 1000} kHz · ${d.bufferFrames} (${((d.bufferFrames / d.rate) * 1000).toFixed(1)} ms)`,
      buses: d.buses.filter((b) => b !== 'audition').map((b) => show.busName(b)).join(', '),
      load: budget > 0 ? busy / budget : null,
      peak: d.peak,
      late: p ? d.late - p.late : 0,
      lateTotal: d.late,
    }
  }),
)
const underruns = computed(() => (prev.value && now.value ? now.value.audio.underruns - prev.value.audio.underruns : 0))
const buses = computed(() =>
  (now.value?.video.buses ?? []).map((b) => {
    const p = prev.value?.video.buses.find((x) => x.id === b.id)
    const f = p ? b.frames - p.frames : 0
    return {
      id: b.id,
      name: show.targetName(b.id),
      kind: t(`settings.kind.${b.kind}`),
      fps: dt.value ? f / dt.value : 0,
      drawMs: f > 0 && p ? (b.drawNs - p.drawNs) / f / 1e6 : null,
      peakMs: b.peakUs / 1000,
      late: p ? b.late - p.late : 0,
      lateTotal: b.late,
      layers: b.layers,
    }
  }),
)

const pct = (v: number | null) => (v === null ? '—' : `${(v * 100).toFixed(v < 0.1 ? 1 : 0)}%`)
const mb = (b: number) => `${(b / 1048576).toFixed(0)} MB`
/** green under half the budget, amber under 80 %, red above */
const level = (v: number | null) => (v === null ? '' : v < 0.5 ? 'ok' : v < 0.8 ? 'mid' : 'bad')

// ---------- dragging the panel by its title ----------
const pos = ref({ right: 16, bottom: 52 })
let drag: { x: number; y: number; right: number; bottom: number } | null = null
function startDrag(e: MouseEvent) {
  if ((e.target as HTMLElement).closest('button')) return
  drag = { x: e.clientX, y: e.clientY, ...pos.value }
  window.addEventListener('mousemove', moveDrag)
  window.addEventListener('mouseup', endDrag)
}
function moveDrag(e: MouseEvent) {
  if (!drag) return
  pos.value = {
    right: Math.max(0, Math.min(window.innerWidth - 120, drag.right - (e.clientX - drag.x))),
    bottom: Math.max(0, Math.min(window.innerHeight - 60, drag.bottom - (e.clientY - drag.y))),
  }
}
function endDrag() {
  drag = null
  window.removeEventListener('mousemove', moveDrag)
  window.removeEventListener('mouseup', endDrag)
}
</script>

<template>
  <section class="perf" role="dialog" :aria-label="t('perf.title')" :style="{ right: pos.right + 'px', bottom: pos.bottom + 'px' }">
    <header @mousedown="startDrag">
      <Activity :size="15" />
      <strong>{{ t('perf.title') }}</strong>
      <span class="muted small">{{ t('perf.every') }}</span>
      <button class="icon" :title="t('common.close')" :aria-label="t('common.close')" @click="emit('close')"><X :size="15" /></button>
    </header>
    <div class="body">
      <p v-if="!isTauri" class="muted small">{{ t('perf.browser') }}</p>
      <p v-if="error" class="bad small">{{ error }}</p>

      <template v-if="isTauri">
        <h4>{{ t('perf.process') }}</h4>
        <div class="kv">
          <span>{{ t('perf.cpu') }}</span>
          <span :class="level(cpu ? cpu.total : null)"
            >{{ pct(cpu ? cpu.total : null) }}<span v-if="cpu" class="muted small"> · {{ t('perf.cores', { n: cpu.cores.toFixed(2), of: now?.process.cpus ?? 0 }) }}</span></span
          >
          <span>{{ t('perf.memory') }}</span>
          <span>{{ now ? mb(now.process.workingSet) : '—' }}<span v-if="now" class="muted small"> · {{ t('perf.private', { mb: mb(now.process.private) }) }}</span></span>
        </div>

        <h4>{{ t('perf.audio') }}</h4>
        <table v-if="devices.length">
          <thead>
            <tr>
              <th>{{ t('perf.device') }}</th>
              <th>{{ t('perf.load') }}</th>
              <th>{{ t('perf.peak') }}</th>
              <th :title="t('perf.lateHint')">{{ t('perf.late') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="d in devices" :key="d.key">
              <td>
                <span class="name">{{ d.name }}</span>
                <span class="muted small">{{ d.host }} · {{ d.format }}<template v-if="d.buses"> · {{ d.buses }}</template></span>
              </td>
              <td>
                <div class="bar" :class="level(d.load)"><span :style="{ width: Math.min(100, (d.load ?? 0) * 100) + '%' }"></span></div>
                <span class="mono small" :class="level(d.load)">{{ pct(d.load) }}</span>
              </td>
              <td class="mono small" :class="level(d.peak)">{{ pct(d.peak) }}</td>
              <td class="mono small" :class="{ bad: d.late > 0 }">{{ d.late }}<span class="muted"> / {{ d.lateTotal }}</span></td>
            </tr>
          </tbody>
        </table>
        <p v-else class="muted small">{{ t('perf.noDevices') }}</p>
        <div class="kv">
          <span>{{ t('perf.voices') }}</span>
          <span>{{ now?.audio.voices ?? '—' }}<span class="muted small"> · {{ t('perf.prepared', { n: now?.audio.prepared ?? 0 }) }} · {{ t('perf.decoders', { n: now?.audio.decoders ?? 0 }) }}</span></span>
          <span :title="t('perf.gapsHint')">{{ t('perf.gaps') }}</span>
          <span :class="{ bad: underruns > 0 }">{{ underruns }}<span class="muted small"> · {{ t('perf.total', { n: now?.audio.underruns ?? 0 }) }}</span></span>
        </div>

        <h4>{{ t('perf.video') }}</h4>
        <table v-if="buses.length">
          <thead>
            <tr>
              <th>{{ t('perf.bus') }}</th>
              <th>fps</th>
              <th :title="t('perf.drawHint')">{{ t('perf.draw') }}</th>
              <th :title="t('perf.lateFramesHint')">{{ t('perf.late') }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="b in buses" :key="b.id">
              <td>
                <span class="name">{{ b.name }}</span>
                <span class="muted small">{{ b.kind }} · {{ t('perf.layers', { n: b.layers }) }}</span>
              </td>
              <td class="mono small">{{ b.fps ? b.fps.toFixed(0) : '—' }}</td>
              <td class="mono small">{{ b.drawMs === null ? '—' : b.drawMs.toFixed(1) }}<span class="muted"> / {{ b.peakMs.toFixed(1) }} ms</span></td>
              <td class="mono small" :class="{ bad: b.late > 0 }">{{ b.late }}<span class="muted"> / {{ b.lateTotal }}</span></td>
            </tr>
          </tbody>
        </table>
        <p v-else class="muted small">{{ t('perf.noVideo') }}</p>
        <div class="kv">
          <span>{{ t('perf.videoDecoders') }}</span>
          <span>{{ now?.video.decoders ?? '—' }}<span class="muted small"> · {{ t('perf.onGpu', { n: now?.video.hardwareDecoders ?? 0 }) }}</span></span>
        </div>
      </template>

      <h4>{{ t('perf.ui') }}</h4>
      <div class="kv">
        <span>{{ t('perf.uiFps') }}</span>
        <span :class="{ bad: uiFps > 0 && uiFps < 30 }">{{ uiFps || '—' }}</span>
        <span :title="t('perf.longHint')">{{ t('perf.long') }}</span>
        <span :class="{ bad: longTasks > 0 }">{{ longTasks }}<span class="muted small"> · {{ t('perf.total', { n: longTasksTotal }) }}</span></span>
        <template v-if="heapMb !== null">
          <span>{{ t('perf.heap') }}</span>
          <span>{{ heapMb.toFixed(0) }} MB</span>
        </template>
      </div>
    </div>
  </section>
</template>

<style scoped>
.perf {
  position: fixed;
  z-index: 70;
  width: 440px;
  max-height: calc(100vh - 80px);
  display: flex;
  flex-direction: column;
  background: var(--bg-3);
  border: 1px solid var(--line);
  border-radius: 8px;
  box-shadow: 0 10px 30px rgba(0, 0, 0, 0.5);
  font-size: 12px;
}
header {
  display: flex;
  align-items: center;
  gap: 8px;
  padding: 6px 8px 6px 12px;
  border-bottom: 1px solid var(--line);
  cursor: move;
  user-select: none;
}
header strong {
  font-size: 12px;
}
header .icon {
  margin-left: auto;
  padding: 3px;
}
.body {
  overflow-y: auto;
  overscroll-behavior: contain;
  padding: 4px 12px 12px;
}
h4 {
  margin: 12px 0 6px;
  font-size: 10px;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--text-3);
}
.kv {
  display: grid;
  grid-template-columns: 120px 1fr;
  gap: 3px 10px;
  margin-top: 6px;
}
.kv > :nth-child(odd) {
  color: var(--text-2);
}
table {
  width: 100%;
  border-collapse: collapse;
}
th {
  text-align: left;
  font-weight: 400;
  font-size: 11px;
  color: var(--text-3);
  padding: 2px 4px;
}
td {
  padding: 4px;
  border-top: 1px solid var(--line);
  vertical-align: top;
}
td:first-child {
  display: flex;
  flex-direction: column;
  min-width: 0;
  max-width: 200px;
}
.name {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.bar {
  width: 70px;
  height: 5px;
  border-radius: 3px;
  background: var(--bg-4);
  overflow: hidden;
  margin: 4px 0 2px;
}
.bar span {
  display: block;
  height: 100%;
  background: currentColor;
}
.ok {
  color: var(--go);
}
.mid {
  color: var(--warn);
}
.bad {
  color: var(--stop);
}
.small {
  font-size: 11px;
}
</style>
