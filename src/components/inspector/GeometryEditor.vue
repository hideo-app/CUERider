<script setup lang="ts">
// A video's or a text's geometry on the output: position, scale (aspect locked or not),
// rotation, crop (video), layer. The preview can be dragged: the picture to move it, its
// corner to scale it, the round handle above it to turn it. Changes go out live (`change`).
import { computed, ref } from 'vue'
import { Link, Unlink } from 'lucide-vue-next'
import { cleanGeometry, geometryOf, isDefaultGeometry, type Crop, type Geometry } from '../../model/geometry'
import { t } from '../../i18n'

const props = defineProps<{ target: { geometry?: Geometry }; crop?: boolean }>()
const emit = defineEmits<{ change: [] }>()

const g = computed(() => geometryOf(props.target.geometry))
const locked = ref(props.target.geometry?.scaleY === undefined)

/** a change: kept only when it is not the default (no field = as fitted) */
function update(patch: Partial<Geometry>) {
  const next = { ...g.value, ...patch }
  if (locked.value) delete next.scaleY
  props.target.geometry = isDefaultGeometry(next) ? undefined : (cleanGeometry(next) ?? undefined)
  emit('change')
}
function setCrop(side: keyof Crop, v: number) {
  update({ crop: { ...g.value.crop, [side]: v } })
}
function toggleLock() {
  locked.value = !locked.value
  if (locked.value) update({ scaleY: undefined })
  else update({ scaleY: g.value.scale })
}
function reset() {
  props.target.geometry = undefined
  locked.value = true
  emit('change')
}

// ---------- preview: a 16:9 canvas, the picture as a full-canvas rectangle placed on it
const PW = 240
const PH = 135
const geo = computed(() => {
  const v = g.value
  const sx = v.scale
  const sy = v.scaleY ?? v.scale
  const cx = PW / 2 + (v.x / 100) * PW
  const cy = PH / 2 + (v.y / 100) * PH
  const a = (v.rotation * Math.PI) / 180
  /** a point of the full picture (u, v in -0.5…0.5) on the canvas */
  const at = (u: number, w: number) => {
    const dx = u * PW * sx
    const dy = w * PH * sy
    return { x: cx + dx * Math.cos(a) - dy * Math.sin(a), y: cy + dx * Math.sin(a) + dy * Math.cos(a) }
  }
  const c = props.crop ? v.crop : { l: 0, r: 0, t: 0, b: 0 }
  const u0 = -0.5 + c.l / 100
  const u1 = 0.5 - c.r / 100
  const w0 = -0.5 + c.t / 100
  const w1 = 0.5 - c.b / 100
  const poly = [at(u0, w0), at(u1, w0), at(u1, w1), at(u0, w1)]
  // the rotation handle: above the top edge's middle, outwards
  const top = at(0, -0.5)
  const out = { x: Math.sin(a), y: -Math.cos(a) }
  return { cx, cy, poly: poly.map((p) => `${p.x},${p.y}`).join(' '), corner: at(0.5, 0.5), rot: { x: top.x + out.x * 14, y: top.y + out.y * 14 }, top }
})

const svg = ref<SVGSVGElement | null>(null)
type Drag = { kind: 'move' | 'scale' | 'rotate'; start: { x: number; y: number }; g: Geometry }
let drag: Drag | null = null
function point(e: PointerEvent) {
  const m = svg.value?.getScreenCTM()
  if (!m) return { x: 0, y: 0 }
  const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(m.inverse())
  return { x: p.x, y: p.y }
}
function down(kind: Drag['kind'], e: PointerEvent) {
  ;(e.target as Element).setPointerCapture(e.pointerId)
  drag = { kind, start: point(e), g: { ...g.value, crop: { ...g.value.crop } } }
}
function move(e: PointerEvent) {
  if (!drag) return
  const p = point(e)
  const s = drag.start
  const g0 = drag.g
  if (drag.kind === 'move') {
    const r = (v: number) => Math.round(v * 2) / 2
    update({ x: r(g0.x + ((p.x - s.x) / PW) * 100), y: r(g0.y + ((p.y - s.y) / PH) * 100) })
    return
  }
  const cx = PW / 2 + (g0.x / 100) * PW
  const cy = PH / 2 + (g0.y / 100) * PH
  if (drag.kind === 'scale') {
    const k = Math.hypot(p.x - cx, p.y - cy) / Math.max(1, Math.hypot(s.x - cx, s.y - cy))
    const r = (v: number) => Math.max(0, Math.round(v * 100) / 100)
    update(locked.value ? { scale: r(g0.scale * k) } : { scale: r(g0.scale * k), scaleY: r((g0.scaleY ?? g0.scale) * k) })
    return
  }
  const turn = ((Math.atan2(p.y - cy, p.x - cx) - Math.atan2(s.y - cy, s.x - cx)) * 180) / Math.PI
  // Shift: steps of 15°
  let rot = g0.rotation + turn
  rot = e.shiftKey ? Math.round(rot / 15) * 15 : Math.round(rot * 2) / 2
  update({ rotation: ((rot + 540) % 360) - 180 })
}
function up() {
  drag = null
}
const num = (e: Event) => Number((e.target as HTMLInputElement).value)
</script>

<template>
  <div class="geo">
    <svg
      ref="svg"
      :viewBox="`-30 -24 ${PW + 60} ${PH + 48}`"
      class="preview"
      role="img"
      :aria-label="t('geo.preview')"
      @pointermove="move"
      @pointerup="up"
      @pointercancel="up"
    >
      <title>{{ t('geo.dragHint') }}</title>
      <rect x="0" y="0" :width="PW" :height="PH" class="canvas" />
      <polygon :points="geo.poly" class="pic" @pointerdown="down('move', $event)" />
      <line :x1="geo.top.x" :y1="geo.top.y" :x2="geo.rot.x" :y2="geo.rot.y" class="arm" />
      <circle :cx="geo.rot.x" :cy="geo.rot.y" r="5" class="handle rot" @pointerdown="down('rotate', $event)" />
      <rect :x="geo.corner.x - 5" :y="geo.corner.y - 5" width="10" height="10" class="handle" @pointerdown="down('scale', $event)" />
      <circle :cx="geo.cx" :cy="geo.cy" r="2" class="centre" />
    </svg>
    <div class="fields">
      <label>X</label>
      <input type="range" min="-100" max="100" step="0.5" :value="g.x" @input="update({ x: num($event) })" @dblclick="update({ x: 0 })" />
      <input type="number" step="0.5" :value="g.x" @change="update({ x: num($event) })" /><span class="u">%</span>
      <label>Y</label>
      <input type="range" min="-100" max="100" step="0.5" :value="g.y" @input="update({ y: num($event) })" @dblclick="update({ y: 0 })" />
      <input type="number" step="0.5" :value="g.y" @change="update({ y: num($event) })" /><span class="u">%</span>
      <label class="scale">
        {{ t('geo.scale') }}
        <button type="button" class="icon" :title="locked ? t('geo.unlock') : t('geo.lock')" :aria-pressed="locked" @click="toggleLock">
          <Link v-if="locked" :size="12" /><Unlink v-else :size="12" />
        </button>
      </label>
      <input type="range" min="0" max="400" step="1" :value="Math.round(g.scale * 100)" @input="update({ scale: num($event) / 100 })" @dblclick="update({ scale: 1 })" />
      <input type="number" min="0" step="1" :value="Math.round(g.scale * 100)" @change="update({ scale: num($event) / 100 })" /><span class="u">%</span>
      <template v-if="!locked">
        <label>{{ t('geo.scaleY') }}</label>
        <input type="range" min="0" max="400" step="1" :value="Math.round((g.scaleY ?? g.scale) * 100)" @input="update({ scaleY: num($event) / 100 })" />
        <input type="number" min="0" step="1" :value="Math.round((g.scaleY ?? g.scale) * 100)" @change="update({ scaleY: num($event) / 100 })" /><span class="u">%</span>
      </template>
      <label>{{ t('geo.rotation') }}</label>
      <input type="range" min="-180" max="180" step="0.5" :value="g.rotation" @input="update({ rotation: num($event) })" @dblclick="update({ rotation: 0 })" />
      <input type="number" step="0.5" :value="g.rotation" @change="update({ rotation: num($event) })" /><span class="u">°</span>
      <template v-if="crop">
        <label>{{ t('geo.crop') }}</label>
        <div class="crop">
          <span v-for="side in ['l', 'r', 't', 'b'] as const" :key="side" class="side">
            <span class="muted small">{{ t(`geo.crop.${side}`) }}</span>
            <input type="number" min="0" max="99" step="0.5" :value="g.crop[side]" @change="setCrop(side, num($event))" />
          </span>
        </div>
        <span></span><span class="u">%</span>
      </template>
      <label>{{ t('geo.layer') }}</label>
      <input type="number" min="0" max="99" step="1" :value="g.layer" class="layer" :title="t('geo.layerHint')" @change="update({ layer: num($event) })" />
      <span></span><span></span>
    </div>
    <button v-if="target.geometry" type="button" class="reset small-btn" @click="reset">{{ t('geo.reset') }}</button>
  </div>
</template>

<style scoped>
.geo {
  display: flex;
  flex-direction: column;
  gap: 6px;
  min-width: 0;
}
.preview {
  width: 100%;
  max-width: 300px;
  height: auto;
  touch-action: none;
  user-select: none;
}
.canvas {
  fill: var(--bg-2);
  stroke: var(--line);
}
.pic {
  fill: var(--accent);
  fill-opacity: 0.35;
  stroke: var(--accent);
  stroke-width: 1;
  cursor: move;
}
.arm {
  stroke: var(--accent);
  stroke-width: 1;
}
.handle {
  fill: var(--bg);
  stroke: var(--accent);
  stroke-width: 1.5;
  cursor: nwse-resize;
}
.handle.rot {
  cursor: grab;
}
.centre {
  fill: var(--accent);
  pointer-events: none;
}
.fields {
  display: grid;
  grid-template-columns: 90px minmax(80px, 1fr) 64px 14px;
  gap: 4px 8px;
  align-items: center;
}
.fields input[type='number'] {
  width: 64px;
}
.scale {
  display: flex;
  align-items: center;
  gap: 4px;
}
.u {
  color: var(--text-3);
  font-size: 11px;
}
.crop {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
}
.crop .side {
  display: flex;
  align-items: center;
  gap: 3px;
}
.crop input {
  width: 52px !important;
}
.reset {
  align-self: flex-start;
}
</style>
