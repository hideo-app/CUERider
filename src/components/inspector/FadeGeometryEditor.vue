<script setup lang="ts">
// A Fade cue's picture geometry: each part (position, scale, rotation, crop) on or off,
// with the value it goes to (relative mode: added, scale multiplied).
import type { Cue, FadeCue } from '../../types'
import { geometryOf } from '../../model/geometry'
import { t } from '../../i18n'

const props = defineProps<{ cue: FadeCue; target: Cue | null }>()

const num = (e: Event) => Number((e.target as HTMLInputElement).value)

/** what the target is set to now ("set from target") */
function setFromTarget() {
  const tg = props.target
  if (!tg || (tg.type !== 'video' && tg.type !== 'text')) return
  const g = geometryOf(tg.geometry)
  const f = props.cue.geometry
  f.x.value = g.x
  f.y.value = g.y
  f.scale.value = g.scale
  f.rotation.value = g.rotation
  f.crop.value = { ...g.crop }
}
defineExpose({ setFromTarget })
</script>

<template>
  <template v-if="target && (target.type === 'video' || target.type === 'text')">
    <label class="check"><input type="checkbox" v-model="cue.geometry.x.enabled" /> X</label>
    <div class="slider">
      <input type="range" :min="cue.relative ? -200 : -100" :max="cue.relative ? 200 : 100" step="0.5" v-model.number="cue.geometry.x.value" :disabled="!cue.geometry.x.enabled" />
      <span class="val">{{ cue.relative && cue.geometry.x.value > 0 ? '+' : '' }}{{ cue.geometry.x.value }}%</span>
    </div>
    <label class="check"><input type="checkbox" v-model="cue.geometry.y.enabled" /> Y</label>
    <div class="slider">
      <input type="range" :min="cue.relative ? -200 : -100" :max="cue.relative ? 200 : 100" step="0.5" v-model.number="cue.geometry.y.value" :disabled="!cue.geometry.y.enabled" />
      <span class="val">{{ cue.relative && cue.geometry.y.value > 0 ? '+' : '' }}{{ cue.geometry.y.value }}%</span>
    </div>
    <label class="check"><input type="checkbox" v-model="cue.geometry.scale.enabled" /> {{ t('geo.scale') }}</label>
    <div class="slider">
      <input type="range" min="0" max="400" step="1" :value="Math.round(cue.geometry.scale.value * 100)" :disabled="!cue.geometry.scale.enabled" @input="cue.geometry.scale.value = num($event) / 100" />
      <span class="val">{{ cue.relative ? '×' : '' }}{{ Math.round(cue.geometry.scale.value * 100) }}%</span>
    </div>
    <label class="check"><input type="checkbox" v-model="cue.geometry.rotation.enabled" /> {{ t('geo.rotation') }}</label>
    <div class="slider">
      <input type="range" min="-360" max="360" step="0.5" v-model.number="cue.geometry.rotation.value" :disabled="!cue.geometry.rotation.enabled" />
      <span class="val">{{ cue.geometry.rotation.value }}°</span>
    </div>
    <template v-if="target.type === 'video' || target.type === 'text'">
      <label class="check"><input type="checkbox" v-model="cue.geometry.crop.enabled" /> {{ t('geo.crop') }}</label>
      <div class="crop">
        <span v-for="side in ['l', 'r', 't', 'b'] as const" :key="side" class="side">
          <span class="muted small">{{ t(`geo.crop.${side}`) }}</span>
          <input type="number" min="0" max="99" step="0.5" v-model.number="cue.geometry.crop.value[side]" :disabled="!cue.geometry.crop.enabled" />
        </span>
        <span class="muted small">%</span>
      </div>
    </template>
  </template>
</template>

<style scoped>
.crop {
  display: flex;
  gap: 6px;
  flex-wrap: wrap;
  align-items: center;
}
.crop .side {
  display: flex;
  align-items: center;
  gap: 3px;
}
.crop input {
  width: 52px;
}
</style>
