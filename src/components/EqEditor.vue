<script setup lang="ts">
// Parametric EQ: its response drawn (log frequency × dB) with a handle per band to drag
// (frequency, gain; wheel = Q), and the bands as rows below.
import { computed, ref } from 'vue'
import type { FxSlot } from '../types'
import { EQ_BANDS, eqResponse, formatFx, fxValue, type EqBand } from '../model/effects'
import { t, type MessageKey } from '../i18n'

const props = defineProps<{ slot: FxSlot }>()
const emit = defineEmits<{ change: [] }>()

const W = 520
const H = 150
const FMIN = 20
const FMAX = 20000
const DB = 24

const xOf = (f: number) => (Math.log(f / FMIN) / Math.log(FMAX / FMIN)) * W
const fOf = (x: number) => FMIN * Math.pow(FMAX / FMIN, Math.min(Math.max(x / W, 0), 1))
const yOf = (db: number) => H / 2 - (db / DB) * (H / 2)
const dbOf = (y: number) => Math.max(-DB, Math.min(DB, ((H / 2 - y) / (H / 2)) * DB))

const freqs = Array.from({ length: 160 }, (_, i) => FMIN * Math.pow(FMAX / FMIN, i / 159))
const path = computed(() => {
  const r = eqResponse(props.slot, freqs)
  return r.map((db, i) => `${i ? 'L' : 'M'}${xOf(freqs[i]).toFixed(1)},${yOf(Math.max(-DB, Math.min(DB, db))).toFixed(1)}`).join(' ')
})
const grid = [50, 100, 200, 500, 1000, 2000, 5000, 10000]
const hasGain = (b: EqBand) => b !== 'hp' && b !== 'lp'

function v(key: string) {
  return fxValue(props.slot, key)
}
function set(key: string, value: number) {
  props.slot.params[key] = Math.round(value * 1000) / 1000
  emit('change')
}

function bandLabel(b: EqBand): string {
  if (b.startsWith('p')) return t('fx.band.peak', { n: Number(b.slice(1)) })
  return t(`fx.band.${b}` as MessageKey)
}

// ---------- dragging a band's handle
const svg = ref<SVGSVGElement | null>(null)
let dragging: EqBand | null = null
function point(e: PointerEvent) {
  const r = svg.value!.getBoundingClientRect()
  return { x: ((e.clientX - r.left) / r.width) * W, y: ((e.clientY - r.top) / r.height) * H }
}
function down(b: EqBand, e: PointerEvent) {
  dragging = b
  ;(e.target as Element).setPointerCapture(e.pointerId)
  if (v(`${b}On`) < 0.5) set(`${b}On`, 1)
}
function move(e: PointerEvent) {
  if (!dragging) return
  const p = point(e)
  set(`${dragging}Freq`, Math.round(fOf(p.x)))
  if (hasGain(dragging)) set(`${dragging}Gain`, Math.round(dbOf(p.y) * 10) / 10)
}
function up() {
  dragging = null
}
function wheel(b: EqBand, e: WheelEvent) {
  const q = v(`${b}Q`) * (e.deltaY < 0 ? 1.1 : 1 / 1.1)
  set(`${b}Q`, Math.max(0.1, Math.min(18, q)))
}

// a log slider: 0…1000 ↔ value
const toLog = (val: number, min: number, max: number) => (Math.log(val / min) / Math.log(max / min)) * 1000
const fromLog = (x: number, min: number, max: number) => min * Math.pow(max / min, x / 1000)
</script>

<template>
  <div class="eq">
    <svg ref="svg" :viewBox="`0 0 ${W} ${H}`" class="graph" role="img" :aria-label="t('fx.eqGraph')" @pointermove="move" @pointerup="up" @pointercancel="up">
      <line v-for="f in grid" :key="f" :x1="xOf(f)" :x2="xOf(f)" y1="0" :y2="H" class="grid" />
      <line v-for="d in [-12, 0, 12]" :key="d" x1="0" :x2="W" :y1="yOf(d)" :y2="yOf(d)" :class="d === 0 ? 'zero' : 'grid'" />
      <text v-for="f in [100, 1000, 10000]" :key="'t' + f" :x="xOf(f) + 3" :y="H - 4" class="lbl">{{ f >= 1000 ? f / 1000 + 'k' : f }}</text>
      <path :d="path" class="curve" />
      <g v-for="(b, i) in EQ_BANDS" :key="b">
        <circle
          :cx="xOf(v(`${b}Freq`))"
          :cy="hasGain(b) ? yOf(v(`${b}Gain`)) : yOf(0)"
          r="7"
          class="handle"
          :class="{ off: v(`${b}On`) < 0.5 }"
          @pointerdown="down(b, $event)"
          @wheel.prevent="wheel(b, $event)"
        >
          <title>{{ bandLabel(b) }}</title>
        </circle>
        <text :x="xOf(v(`${b}Freq`))" :y="(hasGain(b) ? yOf(v(`${b}Gain`)) : yOf(0)) + 3" class="hl">{{ i + 1 }}</text>
      </g>
    </svg>
    <div class="bands">
      <template v-for="(b, i) in EQ_BANDS" :key="b">
        <label class="on" :title="bandLabel(b)">
          <input type="checkbox" :checked="v(`${b}On`) >= 0.5" @change="set(`${b}On`, ($event.target as HTMLInputElement).checked ? 1 : 0)" />
          <span class="mono">{{ i + 1 }}</span> {{ bandLabel(b) }}
        </label>
        <input type="range" min="0" max="1000" :value="toLog(v(`${b}Freq`), 20, 20000)" :aria-label="t('fx.eq.freq')" @input="set(`${b}Freq`, Math.round(fromLog(Number(($event.target as HTMLInputElement).value), 20, 20000)))" />
        <span class="val mono">{{ formatFx(v(`${b}Freq`), 'hz') }}</span>
        <template v-if="hasGain(b)">
          <input type="range" min="-24" max="24" step="0.1" :value="v(`${b}Gain`)" :aria-label="t('fx.eq.gain')" @input="set(`${b}Gain`, Number(($event.target as HTMLInputElement).value))" @dblclick="set(`${b}Gain`, 0)" />
          <span class="val mono">{{ formatFx(v(`${b}Gain`), 'db') }}</span>
        </template>
        <template v-else><span></span><span></span></template>
        <input type="range" min="0" max="1000" :value="toLog(v(`${b}Q`), 0.1, 18)" :aria-label="t('fx.eq.q')" @input="set(`${b}Q`, fromLog(Number(($event.target as HTMLInputElement).value), 0.1, 18))" />
        <span class="val mono">Q {{ formatFx(v(`${b}Q`), 'q') }}</span>
      </template>
      <span class="on">{{ t('fx.p.gain') }}</span>
      <input type="range" min="-24" max="24" step="0.1" :value="v('gain')" :aria-label="t('fx.p.gain')" @input="set('gain', Number(($event.target as HTMLInputElement).value))" @dblclick="set('gain', 0)" />
      <span class="val mono">{{ formatFx(v('gain'), 'db') }}</span>
    </div>
  </div>
</template>

<style scoped>
.eq {
  display: flex;
  flex-direction: column;
  gap: 8px;
  min-width: 0;
}
.graph {
  width: 100%;
  max-width: 520px;
  height: auto;
  background: var(--bg-2);
  border-radius: 6px;
  touch-action: none;
}
.grid {
  stroke: var(--line);
  stroke-width: 1;
}
.zero {
  stroke: var(--text-3);
  stroke-width: 1;
}
.lbl {
  fill: var(--text-3);
  font-size: 9px;
}
.curve {
  fill: none;
  stroke: var(--accent);
  stroke-width: 2;
}
.handle {
  fill: var(--accent);
  stroke: var(--bg);
  stroke-width: 1.5;
  cursor: grab;
}
.handle.off {
  fill: var(--text-3);
  opacity: 0.6;
}
.hl {
  fill: var(--bg);
  font-size: 9px;
  text-anchor: middle;
  pointer-events: none;
}
.bands {
  display: grid;
  grid-template-columns: 120px minmax(60px, 1fr) 64px minmax(60px, 1fr) 64px minmax(50px, 0.7fr) 56px;
  gap: 4px 8px;
  align-items: center;
  font-size: 12px;
}
.bands .on {
  display: flex;
  align-items: center;
  gap: 4px;
  white-space: nowrap;
}
.val {
  font-size: 11px;
  color: var(--text-2);
}
</style>
