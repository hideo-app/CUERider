<script setup lang="ts">
/**
 * Crosspoint grid (QLab): one row per input, one column per output, a level in dB at each
 * crossing or nothing (off). Click turns a crossing on (0 dB) / off; drag up / down sets
 * its level; arrow keys ±1 dB (Shift: ±6), Delete turns it off. An optional first row
 * holds a level per column (cue outputs), which is never off.
 */
import { ref } from 'vue'
import type { Crosspoints } from '../types'
import { gangLevels } from '../model/matrix'
import { t } from '../i18n'

const props = defineProps<{
  modelValue: Crosspoints
  rowLabels: string[]
  colLabels: string[]
  /** level of each column (dB); shown as the first row when given */
  levels?: number[]
  /** gang of each column level ('' = none): levels with the same letter move together */
  gangs?: string[]
  /** what the corner cell says (rows ↓ / columns →) */
  corner?: string
  disabled?: boolean
}>()
const emit = defineEmits<{ 'update:modelValue': [m: Crosspoints]; 'update:levels': [l: number[]]; 'update:gangs': [g: string[]] }>()

const MIN = -60
const MAX = 12
const clamp = (v: number) => Math.max(MIN, Math.min(MAX, Math.round(v * 2) / 2))

function cell(r: number, c: number): number | null {
  return props.modelValue[r]?.[c] ?? null
}
function level(c: number): number {
  return props.levels?.[c] ?? 0
}

function setCell(r: number, c: number, v: number | null) {
  const m: Crosspoints = props.rowLabels.map((_, ri) => props.colLabels.map((_, ci) => cell(ri, ci)))
  m[r][c] = v === null || v <= MIN ? null : clamp(v)
  emit('update:modelValue', m)
}
function setLevel(c: number, v: number) {
  const l = props.colLabels.map((_, ci) => level(ci))
  emit('update:levels', gangLevels(l, props.gangs, c, clamp(Math.max(MIN, v))))
}
function setGang(c: number, g: string) {
  const out = props.colLabels.map((_, ci) => props.gangs?.[ci] ?? '')
  out[c] = g.trim().slice(0, 2).toUpperCase()
  emit('update:gangs', out)
}

// r = -1: the level row
function value(r: number, c: number): number | null {
  return r < 0 ? level(c) : cell(r, c)
}
function set(r: number, c: number, v: number | null) {
  if (r < 0) setLevel(c, v ?? 0)
  else setCell(r, c, v)
}

/** a press that did not move toggles; a drag sets the level (0.25 dB per pixel) */
const drag = ref<{ r: number; c: number; y: number; from: number; moved: boolean } | null>(null)
function down(e: PointerEvent, r: number, c: number) {
  if (props.disabled || e.button !== 0) return
  ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
  drag.value = { r, c, y: e.clientY, from: value(r, c) ?? 0, moved: false }
}
function move(e: PointerEvent) {
  const d = drag.value
  if (!d) return
  const dy = d.y - e.clientY
  if (!d.moved && Math.abs(dy) < 3) return
  d.moved = true
  set(d.r, d.c, clamp(d.from + dy * 0.25))
}
function up() {
  const d = drag.value
  drag.value = null
  if (!d || d.moved) return
  if (d.r < 0) setLevel(d.c, 0)
  else setCell(d.r, d.c, cell(d.r, d.c) === null ? 0 : null)
}
function key(e: KeyboardEvent, r: number, c: number) {
  if (props.disabled) return
  const v = value(r, c)
  const step = e.shiftKey ? 6 : 1
  if (e.key === 'ArrowUp') set(r, c, clamp((v ?? MIN) + step))
  else if (e.key === 'ArrowDown') set(r, c, v === null ? null : clamp(v - step))
  else if (e.key === 'Delete' || e.key === 'Backspace') set(r, c, r < 0 ? 0 : null)
  else if (e.key === 'Enter' || e.key === ' ') set(r, c, r < 0 ? 0 : v === null ? 0 : null)
  else if (e.key === '0') set(r, c, 0)
  else return
  e.preventDefault()
}

function show(v: number | null): string {
  if (v === null) return ''
  if (v === 0) return '0'
  return (v > 0 ? '+' : '−') + Math.abs(v).toFixed(Number.isInteger(v) ? 0 : 1)
}
/** brighter the louder: off is empty, -60 dB faint, 0 dB and above full */
function shade(v: number | null): string | undefined {
  if (v === null) return undefined
  const k = Math.max(0.15, Math.min(1, (v - MIN) / -MIN))
  return `color-mix(in srgb, var(--accent) ${Math.round(k * 70)}%, var(--bg-3))`
}
function label(r: number, c: number): string {
  const v = value(r, c)
  const what = r < 0 ? t('matrix.levelOf', { out: props.colLabels[c] }) : t('matrix.cross', { from: props.rowLabels[r], to: props.colLabels[c] })
  return `${what}: ${v === null ? t('matrix.off') : `${show(v)} dB`}`
}
</script>

<template>
  <div class="matrix" :class="{ disabled }">
    <table role="grid" :aria-disabled="disabled || undefined">
      <thead>
        <tr>
          <th class="corner muted small">{{ corner }}</th>
          <th v-for="(cl, c) in colLabels" :key="c" scope="col" class="mono small">{{ cl }}</th>
        </tr>
      </thead>
      <tbody>
        <tr v-if="levels" class="levels">
          <th scope="row" class="small">{{ t('matrix.level') }}</th>
          <td v-for="(_, c) in colLabels" :key="c">
            <button
              type="button"
              class="cell on"
              :disabled="disabled"
              :aria-label="label(-1, c)"
              :title="label(-1, c)"
              :style="{ background: shade(level(c)) }"
              @pointerdown="down($event, -1, c)"
              @pointermove="move"
              @pointerup="up"
              @pointercancel="drag = null"
              @keydown="key($event, -1, c)"
            >
              {{ show(level(c)) }}
            </button>
          </td>
        </tr>
        <tr v-if="levels && gangs" class="gangs">
          <th scope="row" class="small" :title="t('matrix.gangHint')">{{ t('matrix.gang') }}</th>
          <td v-for="(cl, c) in colLabels" :key="c">
            <input
              class="gang mono"
              :value="gangs[c] ?? ''"
              :disabled="disabled"
              maxlength="2"
              :aria-label="t('matrix.gangOf', { out: cl })"
              :title="t('matrix.gangHint')"
              @change="setGang(c, ($event.target as HTMLInputElement).value)"
            />
          </td>
        </tr>
        <tr v-for="(rl, r) in rowLabels" :key="r">
          <th scope="row" class="mono small">{{ rl }}</th>
          <td v-for="(_, c) in colLabels" :key="c">
            <button
              type="button"
              class="cell"
              :class="{ on: cell(r, c) !== null }"
              :disabled="disabled"
              :aria-label="label(r, c)"
              :aria-pressed="cell(r, c) !== null"
              :title="label(r, c)"
              :style="{ background: shade(cell(r, c)) }"
              @pointerdown="down($event, r, c)"
              @pointermove="move"
              @pointerup="up"
              @pointercancel="drag = null"
              @keydown="key($event, r, c)"
            >
              {{ show(cell(r, c)) }}
            </button>
          </td>
        </tr>
      </tbody>
    </table>
  </div>
</template>

<style scoped>
.matrix {
  max-width: 100%;
  overflow-x: auto;
}
table {
  border-collapse: separate;
  border-spacing: 2px;
}
th {
  font-weight: 500;
  color: var(--text-2);
  padding: 0 4px;
  text-align: center;
  white-space: nowrap;
}
th[scope='row'] {
  text-align: right;
}
.corner {
  text-align: left;
  font-weight: 400;
}
td {
  padding: 0;
}
.cell {
  width: 38px;
  height: 24px;
  padding: 0;
  border: 1px solid var(--line);
  border-radius: 4px;
  background: var(--bg-2);
  color: var(--text);
  font-family: var(--mono);
  font-size: 11px;
  cursor: ns-resize;
  touch-action: none;
  user-select: none;
}
.cell:not(.on) {
  cursor: pointer;
}
.cell:hover:not(:disabled) {
  border-color: var(--line-strong);
}
.cell:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.levels .cell {
  border-style: dashed;
}
.gang {
  width: 38px;
  height: 20px;
  padding: 0;
  text-align: center;
  font-size: 11px;
}
.disabled .cell {
  opacity: 0.5;
  cursor: default;
}
</style>
