<script setup lang="ts">
// Level envelope of a media cue: points (cue seconds, dB) with straight lines between them,
// drawn over the cue's length; the table holds the exact values.
import { computed } from 'vue'
import { Plus, X } from 'lucide-vue-next'
import type { MediaCue } from '../../types'
import { mediaLength } from '../../types'
import { cleanEnvelope, envelopeDb } from '../../model/envelope'
import { formatTime } from '../../utils/format'
import { t } from '../../i18n'
import TimeInput from '../TimeInput.vue'

const props = defineProps<{ cue: MediaCue }>()

const points = computed(() => props.cue.envelope ?? [])
/** what the graph spans: one pass of the cue, or past the last point */
const span = computed(() => Math.max(mediaLength(props.cue), ...points.value.map((p) => p.t * 1.1), 1))

const W = 300
const H = 64
const x = (tm: number) => (tm / span.value) * W
const y = (db: number) => ((12 - db) / 72) * H
const line = computed(() => {
  const n = 60
  return Array.from({ length: n + 1 }, (_, i) => {
    const tm = (i / n) * span.value
    return `${x(tm).toFixed(1)},${y(envelopeDb(points.value, tm)).toFixed(1)}`
  }).join(' ')
})

function commit(list = points.value) {
  props.cue.envelope = cleanEnvelope(list)
}
function add() {
  const last = points.value[points.value.length - 1]
  const tm = last ? Math.min(span.value, last.t + Math.max(1, span.value / 10)) : 0
  commit([...points.value, { t: tm, db: last?.db ?? 0 }])
}
function remove(i: number) {
  commit(points.value.filter((_, k) => k !== i))
}
function setT(i: number, v: number) {
  commit(points.value.map((p, k) => (k === i ? { ...p, t: v } : p)))
}
function setDb(i: number, v: number) {
  commit(points.value.map((p, k) => (k === i ? { ...p, db: v } : p)))
}
</script>

<template>
  <div class="env">
    <svg v-if="points.length" :viewBox="`0 0 ${W} ${H}`" class="graph" role="img" :aria-label="t('env.graph')">
      <line :x1="0" :x2="W" :y1="y(0)" :y2="y(0)" class="zero" />
      <polyline :points="line" class="curve" />
      <circle v-for="(p, i) in points" :key="i" :cx="x(p.t)" :cy="y(p.db)" r="3" class="dot" />
    </svg>
    <table v-if="points.length" class="pts">
      <thead>
        <tr>
          <th>{{ t('env.time') }}</th>
          <th>dB</th>
          <th></th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="(p, i) in points" :key="i">
          <td><TimeInput :model-value="p.t" @update:model-value="setT(i, $event)" /></td>
          <td><input type="number" min="-60" max="12" step="0.5" :value="p.db" style="width: 70px" @change="setDb(i, +($event.target as HTMLInputElement).value)" /></td>
          <td>
            <button class="icon del" :aria-label="t('env.remove', { n: i + 1 })" :title="t('env.remove', { n: i + 1 })" @click="remove(i)"><X :size="13" /></button>
          </td>
        </tr>
      </tbody>
    </table>
    <div class="inline">
      <button @click="add"><Plus :size="14" /> {{ t('env.add') }}</button>
      <span class="muted small">{{ points.length ? t('env.hintLen', { len: formatTime(mediaLength(cue)) }) : t('env.hint') }}</span>
    </div>
  </div>
</template>

<style scoped>
.env {
  display: flex;
  flex-direction: column;
  gap: 6px;
}
.graph {
  width: 100%;
  max-width: 420px;
  height: 64px;
  background: var(--bg-2);
  border: 1px solid var(--line);
  border-radius: 4px;
}
.zero {
  stroke: var(--line-strong);
  stroke-dasharray: 3 3;
}
.curve {
  fill: none;
  stroke: var(--accent);
  stroke-width: 1.5;
}
.dot {
  fill: var(--accent);
}
.pts th {
  font-weight: 500;
  color: var(--text-2);
  text-align: left;
}
</style>
