<script setup lang="ts">
/**
 * Faint waveform behind an On air row: the part of the file the cue plays
 * (start → end point), in the cue colour. Purely decorative: no events.
 */
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { getPeaks, type PeakData } from '../engine/waveform'

const props = defineProps<{ file: string; startAt: number; endAt: number }>()

const canvas = ref<HTMLCanvasElement>()
let data: PeakData | null = null
let ro: ResizeObserver | null = null

function draw() {
  const c = canvas.value
  if (!c || !data || !data.peaks.length || data.duration <= 0) return
  const dpr = window.devicePixelRatio || 1
  const w = c.clientWidth
  const h = c.clientHeight
  if (!w || !h) return
  c.width = Math.round(w * dpr)
  c.height = Math.round(h * dpr)
  const g = c.getContext('2d')
  if (!g) return
  g.setTransform(dpr, 0, 0, dpr, 0, 0)
  g.clearRect(0, 0, w, h)
  g.fillStyle = getComputedStyle(c).color
  const n = data.peaks.length
  const end = props.endAt > 0 ? Math.min(props.endAt, data.duration) : data.duration
  const from = Math.max(0, Math.min(n, (props.startAt / data.duration) * n))
  const to = Math.max(from + 1, Math.min(n, (end / data.duration) * n))
  const mid = h / 2
  // one bar every 2 px, the loudest bucket under it
  for (let x = 0; x < w; x += 2) {
    const a = Math.floor(from + ((to - from) * x) / w)
    const b = Math.max(a + 1, Math.floor(from + ((to - from) * (x + 2)) / w))
    let v = 0
    for (let i = a; i < b && i < n; i++) v = Math.max(v, data.peaks[i])
    const bar = Math.max(0.5, v * (mid - 1))
    g.fillRect(x, mid - bar, 1.5, bar * 2)
  }
}

async function load() {
  data = null
  canvas.value?.getContext('2d')?.clearRect(0, 0, canvas.value.width, canvas.value.height)
  const file = props.file
  if (!file) return
  try {
    const peaks = await getPeaks(file)
    // a slower answer for an earlier file never replaces the current one
    if (file !== props.file) return
    data = peaks
    draw()
  } catch {
    /* no waveform for this file: the row stays plain */
  }
}

watch(() => props.file, load)
watch(() => [props.startAt, props.endAt], draw)
onMounted(() => {
  load()
  if (canvas.value) {
    ro = new ResizeObserver(draw)
    ro.observe(canvas.value)
  }
})
onBeforeUnmount(() => ro?.disconnect())
</script>

<template>
  <canvas ref="canvas" class="wave" aria-hidden="true"></canvas>
</template>

<style scoped>
.wave {
  position: absolute;
  inset: 0 0 7px 0;
  width: 100%;
  height: calc(100% - 7px);
  color: var(--c);
  opacity: 0.2;
  pointer-events: none;
}
</style>
