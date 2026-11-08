<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { audioEngine } from '../engine/audioEngine'
import { gainToDb, meterFraction } from '../utils/format'
import type { BusId } from '../types'
import { t } from '../i18n'

const props = defineProps<{ bus: BusId }>()

const canvas = ref<HTMLCanvasElement>()
let raf = 0
// one bar per output of the bus (its patch), up to 16
const hold: number[] = new Array(16).fill(0)
const holdTime: number[] = new Array(16).fill(0)
const level: number[] = new Array(16).fill(0)

// the theme's colours (style.css), read once
let colors = { go: '#2ecc71', warn: '#ffc53d', stop: '#e5484d', text: '#e6e8ee' }
function readColors() {
  const s = getComputedStyle(document.documentElement)
  const v = (name: string, or: string) => s.getPropertyValue(name).trim() || or
  colors = { go: v('--go', colors.go), warn: v('--warn', colors.warn), stop: v('--stop', colors.stop), text: v('--text', colors.text) }
}

// made again only when the canvas changes size, not on every frame
let ctx: CanvasRenderingContext2D | null = null
let grad: CanvasGradient | null = null
/** what the last frame drew: silent bars are not drawn again */
let drawnBars = -1
let drewSilence = false

function draw() {
  raf = requestAnimationFrame(draw)
  const c = canvas.value
  if (!c || !ctx || !grad) return
  const g = ctx
  const w = c.width
  const h = c.height
  const peaks = audioEngine().peaks(props.bus)
  const now = performance.now()
  const n = Math.min(16, Math.max(2, peaks.length))
  let silent = true
  for (let i = 0; i < n; i++) if ((peaks[i] ?? 0) > 0 || level[i] > 0.0005 || hold[i] > 0) silent = false
  if (silent && drewSilence && drawnBars === n) return
  drewSilence = silent
  drawnBars = n
  g.clearRect(0, 0, w, h)
  const gap = n > 4 ? 1 : 2
  const barH = (h - gap * (n - 1)) / n
  for (let i = 0; i < n; i++) {
    // smooth decay
    level[i] = Math.max(peaks[i] ?? 0, level[i] * 0.88)
    if (level[i] < 0.0005) level[i] = 0
    const frac = meterFraction(gainToDb(level[i]))
    if (frac >= hold[i] || now - holdTime[i] > 1200) {
      hold[i] = frac
      holdTime[i] = now
    }
    const y = i * (barH + gap)
    g.fillStyle = '#0d0e11'
    g.fillRect(0, y, w, barH)
    g.fillStyle = grad
    g.fillRect(0, y, w * frac, barH)
    if (hold[i] > 0) {
      g.fillStyle = hold[i] > 0.97 ? colors.stop : colors.text
      g.fillRect(Math.max(0, w * hold[i] - 2), y, 2, barH)
    }
  }
}

let ro: ResizeObserver | undefined
// keep the backing bitmap in step with the CSS box (the bus column flexes with the window)
function fit(c: HTMLCanvasElement) {
  const r = window.devicePixelRatio || 1
  c.width = Math.max(1, Math.round(c.clientWidth * r))
  c.height = Math.max(1, Math.round(c.clientHeight * r))
  ctx = c.getContext('2d')
  if (ctx) {
    grad = ctx.createLinearGradient(0, 0, c.width, 0)
    grad.addColorStop(0, colors.go)
    grad.addColorStop(0.75, colors.go)
    grad.addColorStop(0.9, colors.warn)
    grad.addColorStop(1, colors.stop)
  }
  // a resized canvas is blank: drawn again even when silent
  drawnBars = -1
}

onMounted(() => {
  const c = canvas.value!
  readColors()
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
