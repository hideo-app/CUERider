<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { audioEngine } from '../engine/audioEngine'
import { gainToDb } from '../utils/format'
import type { BusId } from '../types'
import { t } from '../i18n'

const props = defineProps<{ bus: BusId }>()

const canvas = ref<HTMLCanvasElement>()
let raf = 0
// one bar per output of the bus (its patch), up to 16
const hold: number[] = new Array(16).fill(0)
const holdTime: number[] = new Array(16).fill(0)
const level: number[] = new Array(16).fill(0)

function draw() {
  raf = requestAnimationFrame(draw)
  const c = canvas.value
  if (!c) return
  const g = c.getContext('2d')!
  const w = c.width
  const h = c.height
  const peaks = audioEngine().peaks(props.bus)
  const now = performance.now()
  g.clearRect(0, 0, w, h)
  const n = Math.min(16, Math.max(2, peaks.length))
  const gap = n > 4 ? 1 : 2
  const barH = (h - gap * (n - 1)) / n
  for (let i = 0; i < n; i++) {
    // smooth decay
    level[i] = Math.max(peaks[i] ?? 0, level[i] * 0.88)
    const db = gainToDb(level[i])
    const frac = Math.max(0, Math.min(1, (db + 60) / 60))
    if (frac >= hold[i] || now - holdTime[i] > 1200) {
      hold[i] = frac
      holdTime[i] = now
    }
    const y = i * (barH + gap)
    g.fillStyle = '#0d0e11'
    g.fillRect(0, y, w, barH)
    const grad = g.createLinearGradient(0, 0, w, 0)
    grad.addColorStop(0, '#2ecc71')
    grad.addColorStop(0.75, '#2ecc71')
    grad.addColorStop(0.9, '#ffc53d')
    grad.addColorStop(1, '#e5484d')
    g.fillStyle = grad
    g.fillRect(0, y, w * frac, barH)
    g.fillStyle = hold[i] > 0.97 ? '#e5484d' : '#e6e8ee'
    g.fillRect(Math.max(0, w * hold[i] - 2), y, 2, barH)
  }
}

let ro: ResizeObserver | undefined
// keep the backing bitmap in step with the CSS box (the bus column flexes with the window)
function fit(c: HTMLCanvasElement) {
  const r = window.devicePixelRatio || 1
  c.width = Math.max(1, Math.round(c.clientWidth * r))
  c.height = Math.max(1, Math.round(c.clientHeight * r))
}

onMounted(() => {
  const c = canvas.value!
  fit(c)
  if (typeof ResizeObserver !== 'undefined') {
    ro = new ResizeObserver(() => fit(c))
    ro.observe(c)
  }
  draw()
})
onBeforeUnmount(() => {
  cancelAnimationFrame(raf)
  ro?.disconnect()
})
</script>

<template>
  <canvas ref="canvas" class="meter" :title="t('meter.title')"></canvas>
</template>

<style scoped>
.meter {
  width: 100%;
  height: 10px;
  border-radius: 3px;
  display: block;
}
</style>
