<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import type { MediaCue } from '../types'
import { getPeaks, type PeakData } from '../engine/waveform'
import { useTransportStore } from '../stores/transport'
import { formatTime } from '../utils/format'
import { t } from '../i18n'

const props = defineProps<{ cue: MediaCue; editable: boolean }>()
const transport = useTransportStore()
const canvas = ref<HTMLCanvasElement>()
const data = ref<PeakData | null>(null)
const error = ref(false)
const loading = ref(false)

const duration = computed(() => data.value?.duration || props.cue.fileDuration || 0)
const end = computed(() => (props.cue.endAt > 0 ? props.cue.endAt : duration.value))

/** playhead in file seconds while the cue is running */
const playPos = computed(() => {
  const r = transport.runningByRef.get(props.cue.id)
  if (!r || r.state === 'prewait') return null
  const len = end.value - props.cue.startAt
  if (len <= 0) return null
  return props.cue.startAt + ((r.elapsed * (props.cue.rate || 1)) % len)
})

async function load() {
  data.value = null
  error.value = false
  if (!props.cue.file) return
  loading.value = true
  try {
    data.value = await getPeaks(props.cue.file)
  } catch {
    error.value = true
  } finally {
    loading.value = false
    draw()
  }
}

function x(time: number, w: number) {
  return duration.value ? (time / duration.value) * w : 0
}

function draw() {
  const c = canvas.value
  if (!c) return
  const ratio = window.devicePixelRatio || 1
  const w = (c.width = c.clientWidth * ratio)
  const h = (c.height = c.clientHeight * ratio)
  const g = c.getContext('2d')!
  g.clearRect(0, 0, w, h)
  g.fillStyle = '#0d0e11'
  g.fillRect(0, 0, w, h)
  const d = data.value
  if (d) {
    const mid = h / 2
    const n = d.peaks.length
    for (let i = 0; i < n; i++) {
      const px = (i / n) * w
      const time = (i / n) * duration.value
      const inside = time >= props.cue.startAt && time <= end.value
      g.fillStyle = inside ? '#3aa8ff' : '#2a3a4a'
      const v = d.peaks[i] * (h / 2 - 2)
      g.fillRect(px, mid - v, Math.max(1, w / n), v * 2 || 1)
    }
  }
  // trimmed areas
  g.fillStyle = 'rgba(0,0,0,0.45)'
  g.fillRect(0, 0, x(props.cue.startAt, w), h)
  g.fillRect(x(end.value, w), 0, w - x(end.value, w), h)
  // slices
  g.fillStyle = '#46a758'
  for (const s of props.cue.slices) g.fillRect(x(s.time, w) - ratio, 0, 2 * ratio, h)
  // start / end
  g.fillStyle = '#2ecc71'
  g.fillRect(x(props.cue.startAt, w), 0, 2 * ratio, h)
  g.fillStyle = '#e5484d'
  g.fillRect(x(end.value, w) - 2 * ratio, 0, 2 * ratio, h)
  // playhead
  if (playPos.value !== null) {
    g.fillStyle = '#ffc53d'
    g.fillRect(x(playPos.value, w), 0, 2 * ratio, h)
  }
}

// ---------- marker dragging ----------
type Drag = { kind: 'start' | 'end' | 'slice'; index: number }
let drag: Drag | null = null

function timeAt(e: MouseEvent): number {
  const r = canvas.value!.getBoundingClientRect()
  return Math.max(0, Math.min(duration.value, ((e.clientX - r.left) / r.width) * duration.value))
}

function hit(e: MouseEvent): Drag | null {
  const r = canvas.value!.getBoundingClientRect()
  const px = e.clientX - r.left
  const near = (time: number) => Math.abs((time / duration.value) * r.width - px) < 6
  for (let i = 0; i < props.cue.slices.length; i++) if (near(props.cue.slices[i].time)) return { kind: 'slice', index: i }
  if (near(props.cue.startAt)) return { kind: 'start', index: 0 }
  if (near(end.value)) return { kind: 'end', index: 0 }
  return null
}

function onDown(e: MouseEvent) {
  if (!props.editable || !duration.value) return
  drag = hit(e)
  if (!drag) return
  e.preventDefault()
  window.addEventListener('mousemove', onMove)
  window.addEventListener('mouseup', onUp, { once: true })
}

function round(v: number) {
  return Math.round(v * 100) / 100
}

function onMove(e: MouseEvent) {
  if (!drag) return
  const time = round(timeAt(e))
  const cue = props.cue
  if (drag.kind === 'start') cue.startAt = Math.min(time, end.value - 0.1)
  else if (drag.kind === 'end') cue.endAt = time >= duration.value - 0.02 ? 0 : Math.max(time, cue.startAt + 0.1)
  else cue.slices[drag.index].time = Math.min(Math.max(time, cue.startAt + 0.05), end.value - 0.05)
}

function onUp() {
  window.removeEventListener('mousemove', onMove)
  if (drag?.kind === 'slice') props.cue.slices.sort((a, b) => a.time - b.time)
  drag = null
}

const cursor = ref('default')
function onHover(e: MouseEvent) {
  cursor.value = props.editable && duration.value && hit(e) ? 'ew-resize' : 'default'
}

/** add a slice where you double-click */
function onDbl(e: MouseEvent) {
  if (!props.editable || !duration.value) return
  const time = round(timeAt(e))
  if (time <= props.cue.startAt || time >= end.value) return
  props.cue.slices.push({ time, playCount: 1 })
  props.cue.slices.sort((a, b) => a.time - b.time)
}

function setFromPlayhead(which: 'start' | 'end') {
  if (playPos.value === null) return
  if (which === 'start') props.cue.startAt = round(playPos.value)
  else props.cue.endAt = round(playPos.value)
}

watch(() => props.cue.file, load)
watch(
  () => [props.cue.startAt, props.cue.endAt, props.cue.slices.map((s) => s.time).join(), playPos.value, data.value],
  () => draw(),
)
let ro: ResizeObserver | null = null
onMounted(() => {
  load()
  ro = new ResizeObserver(() => draw())
  if (canvas.value) ro.observe(canvas.value)
})
onBeforeUnmount(() => ro?.disconnect())
</script>

<template>
  <div class="wave">
    <canvas ref="canvas" :style="{ cursor }" @mousedown="onDown" @mousemove="onHover" @dblclick="onDbl"></canvas>
    <div v-if="loading" class="msg muted">{{ t('wave.loading') }}</div>
    <div v-else-if="error" class="msg muted">{{ t('wave.error') }}</div>
    <div class="row">
      <span class="muted small">{{ t('wave.hint') }}</span>
      <span class="spacer"></span>
      <template v-if="playPos !== null && editable">
        <span class="mono small">{{ formatTime(playPos) }}</span>
        <button class="mini" @click="setFromPlayhead('start')" :title="t('wave.setStart')">⇤</button>
        <button class="mini" @click="setFromPlayhead('end')" :title="t('wave.setEnd')">⇥</button>
      </template>
    </div>
  </div>
</template>

<style scoped>
.wave {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 4px;
}
canvas {
  width: 100%;
  height: 84px;
  border-radius: 6px;
  border: 1px solid var(--line);
  display: block;
}
.msg {
  position: absolute;
  top: 30px;
  left: 0;
  right: 0;
  text-align: center;
  font-size: 12px;
  pointer-events: none;
}
.row {
  display: flex;
  align-items: center;
  gap: 6px;
}
.spacer {
  flex: 1;
}
.small {
  font-size: 11px;
}
.mini {
  padding: 1px 6px;
  font-size: 12px;
}
</style>
