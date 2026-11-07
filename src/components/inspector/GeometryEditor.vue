<script setup lang="ts">
// A video's or a text's geometry on the output: position, scale (aspect locked or not),
// rotation, crop (video), layer; a small preview of where it goes on the canvas.
import { computed, ref } from 'vue'
import { Link, Unlink } from 'lucide-vue-next'
import { cleanGeometry, geometryOf, isDefaultGeometry, type Crop, type Geometry } from '../../model/geometry'
import { t } from '../../i18n'

const props = defineProps<{ target: { geometry?: Geometry }; crop?: boolean }>()

const g = computed(() => geometryOf(props.target.geometry))
const locked = ref(props.target.geometry?.scaleY === undefined)

/** a change: kept only when it is not the default (no field = as fitted) */
function update(patch: Partial<Geometry>) {
  const next = { ...g.value, ...patch }
  if (locked.value) delete next.scaleY
  props.target.geometry = isDefaultGeometry(next) ? undefined : (cleanGeometry(next) ?? undefined)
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
}

// preview: a 16:9 canvas, the picture as a full-canvas rectangle moved, scaled, turned, cut
const PW = 160
const PH = 90
const preview = computed(() => {
  const v = g.value
  const c = props.crop ? v.crop : { l: 0, r: 0, t: 0, b: 0 }
  const sx = v.scale
  const sy = v.scaleY ?? v.scale
  return {
    rect: { x: (c.l / 100) * PW, y: (c.t / 100) * PH, w: PW * (1 - (c.l + c.r) / 100), h: PH * (1 - (c.t + c.b) / 100) },
    transform: `translate(${(v.x / 100) * PW} ${(v.y / 100) * PH}) rotate(${v.rotation} ${PW / 2} ${PH / 2}) translate(${PW / 2} ${PH / 2}) scale(${sx} ${sy}) translate(${-PW / 2} ${-PH / 2})`,
  }
})
const num = (e: Event) => Number((e.target as HTMLInputElement).value)
</script>

<template>
  <div class="geo">
    <svg :viewBox="`-20 -12 ${PW + 40} ${PH + 24}`" class="preview" role="img" :aria-label="t('geo.preview')">
      <rect x="0" y="0" :width="PW" :height="PH" class="canvas" />
      <rect :x="preview.rect.x" :y="preview.rect.y" :width="preview.rect.w" :height="preview.rect.h" :transform="preview.transform" class="pic" />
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
  width: 200px;
  height: auto;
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
  vector-effect: non-scaling-stroke;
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
