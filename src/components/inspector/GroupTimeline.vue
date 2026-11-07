<script setup lang="ts">
// Timeline group (QLab): its cues as bars on one time axis, from their pre-wait for as long
// as they run. Dragging a bar moves its start (the pre-wait); a click selects the cue.
// While the group plays, a line shows where it is.
import { computed, ref } from 'vue'
import type { GroupCue } from '../../types'
import { useShowStore, cueTypeLabel } from '../../stores/show'
import { useTransportStore } from '../../stores/transport'
import { cueEndless, cueLength } from '../../model/length'
import { formatTime } from '../../utils/format'
import { t } from '../../i18n'

const props = defineProps<{ cue: GroupCue }>()
const show = useShowStore()
const transport = useTransportStore()

/** an endless or untimed cue: drawn this long, faded at its end */
const OPEN_S = 5

const rows = computed(() =>
  props.cue.children.map((c) => {
    const len = cueLength(c)
    const endless = cueEndless(c)
    return { cue: c, start: c.preWait, len: endless || !len ? OPEN_S : len, open: endless || !len }
  }),
)
const total = computed(() => Math.max(10, ...rows.value.map((r) => r.start + r.len)) * 1.05)
const pct = (s: number) => `${(s / total.value) * 100}%`

/** the group's position while it plays */
const playing = computed(() => {
  const i = transport.runningByRef.get(props.cue.id)
  return i && i.state !== 'prewait' ? i.elapsed : null
})

/** ruler marks: about 6, on round seconds */
const marks = computed(() => {
  const step = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600].find((s) => total.value / s <= 8) ?? 1200
  return Array.from({ length: Math.floor(total.value / step) + 1 }, (_, i) => i * step)
})

const track = ref<HTMLElement | null>(null)
const drag = ref<{ id: string; x: number; from: number; moved: boolean } | null>(null)

function down(e: PointerEvent, id: string, from: number) {
  if (e.button !== 0) return
  ;(e.currentTarget as HTMLElement).setPointerCapture(e.pointerId)
  drag.value = { id, x: e.clientX, from, moved: false }
}
function move(e: PointerEvent) {
  const d = drag.value
  if (!d || !show.canEdit || !track.value) return
  const dx = e.clientX - d.x
  if (!d.moved && Math.abs(dx) < 3) return
  d.moved = true
  const c = props.cue.children.find((k) => k.id === d.id)
  // a tenth of a second at a time
  if (c) c.preWait = Math.max(0, Math.round((d.from + (dx / track.value.clientWidth) * total.value) * 10) / 10)
}
function up() {
  const d = drag.value
  drag.value = null
  if (d && !d.moved) show.select(d.id)
}
function key(e: KeyboardEvent, id: string) {
  const c = props.cue.children.find((k) => k.id === id)
  if (!c || !show.canEdit) return
  const step = e.shiftKey ? 1 : 0.1
  if (e.key === 'ArrowRight') c.preWait = Math.round((c.preWait + step) * 10) / 10
  else if (e.key === 'ArrowLeft') c.preWait = Math.max(0, Math.round((c.preWait - step) * 10) / 10)
  else return
  e.preventDefault()
}
</script>

<template>
  <div class="tl">
    <div class="ruler">
      <span v-for="m in marks" :key="m" class="mark mono small" :style="{ left: pct(m) }">{{ formatTime(m) }}</span>
    </div>
    <div ref="track" class="rows">
      <div v-for="r in rows" :key="r.cue.id" class="row">
        <button
          type="button"
          class="bar"
          :class="{ open: r.open, sel: show.selectedIds.includes(r.cue.id), running: transport.runningByRef.has(r.cue.id) }"
          :style="{ left: pct(r.start), width: pct(r.len), '--c': r.cue.color || undefined }"
          :title="`${r.cue.number ? r.cue.number + ' · ' : ''}${r.cue.name || cueTypeLabel(r.cue.type)} — ${t('group.tlStart')} ${formatTime(r.start)}${r.open ? '' : ' · ' + formatTime(r.len)}`"
          :aria-label="t('group.tlBar', { name: r.cue.name || cueTypeLabel(r.cue.type), start: formatTime(r.start) })"
          @pointerdown="down($event, r.cue.id, r.start)"
          @pointermove="move"
          @pointerup="up"
          @pointercancel="drag = null"
          @keydown="key($event, r.cue.id)"
        >
          <span class="label">{{ r.cue.number ? r.cue.number + ' ' : '' }}{{ r.cue.name || cueTypeLabel(r.cue.type) }}</span>
        </button>
      </div>
      <div v-if="playing !== null" class="now" :style="{ left: pct(playing) }"></div>
    </div>
    <p class="muted small">{{ show.canEdit ? t('group.tlHint') : t('group.tlHintShow') }}</p>
  </div>
</template>

<style scoped>
.tl {
  display: flex;
  flex-direction: column;
  gap: 4px;
}
.ruler {
  position: relative;
  height: 16px;
  border-bottom: 1px solid var(--line);
}
.mark {
  position: absolute;
  top: 0;
  transform: translateX(2px);
  color: var(--text-2);
  border-left: 1px solid var(--line);
  padding-left: 2px;
}
.rows {
  position: relative;
  display: flex;
  flex-direction: column;
  gap: 3px;
  padding: 3px 0;
}
.row {
  position: relative;
  height: 22px;
}
.bar {
  position: absolute;
  top: 0;
  height: 22px;
  min-width: 6px;
  padding: 0 6px;
  border: 1px solid var(--line-strong);
  border-radius: 4px;
  background: color-mix(in srgb, var(--c, var(--accent)) 35%, var(--bg-2));
  color: var(--text);
  font-size: 11px;
  text-align: left;
  overflow: hidden;
  white-space: nowrap;
  cursor: ew-resize;
  touch-action: none;
}
.bar.open {
  background: linear-gradient(90deg, color-mix(in srgb, var(--c, var(--accent)) 35%, var(--bg-2)) 60%, transparent);
  border-right-style: dashed;
}
.bar.sel {
  border-color: var(--accent);
  box-shadow: 0 0 0 1px var(--accent);
}
.bar.running {
  font-weight: 600;
}
.bar:focus-visible {
  outline: none;
  box-shadow: var(--focus-ring);
}
.label {
  pointer-events: none;
}
.now {
  position: absolute;
  top: 0;
  bottom: 0;
  width: 2px;
  background: var(--danger, #e5484d);
  pointer-events: none;
}
</style>
