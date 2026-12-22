<script setup lang="ts">
import { hotkeyLabel } from '../utils/keyLabels'
import { computed, onBeforeUnmount, ref } from 'vue'
import { CircleOff, CircleX, Play, Plus, Repeat } from 'lucide-vue-next'
import type { BusId, Cue, CueList, TransitionMode } from '../types'
import BusSelect from './BusSelect.vue'
import ListVideoSelect from './ListVideoSelect.vue'
import { defaultTransition, isMediaCue, mediaLength, TRANSITION_MODES } from '../types'
import { useShowStore } from '../stores/show'
import { transitionLabel, useTransportStore, type RunningCue } from '../stores/transport'
import { formatTime } from '../utils/format'
import CueTypeIcon from './CueTypeIcon.vue'
import { pickMediaFiles } from '../platform'
import { t } from '../i18n'
import { openContextMenu } from '../utils/contextMenu'
import { cartMenu } from '../utils/menus'
import { useWindowDrag } from '../utils/windowDrag'

const props = withDefaults(defineProps<{ list: CueList; compact?: boolean }>(), { compact: false })
const show = useShowStore()
const transport = useTransportStore()

/** each cell's running instance is looked up once here, not per template binding */
const cells = computed(() => {
  const out: { r: number; c: number; cue: Cue | undefined; run: RunningCue | undefined }[] = []
  for (let r = 0; r < props.list.rows; r++)
    for (let c = 0; c < props.list.cols; c++) {
      const cue = show.cueAtCell(props.list, r, c)
      out.push({ r, c, cue, run: cue && transport.runningByRef.get(cue.id) })
    }
  return out
})
const selectedSet = computed(() => new Set(show.selectedIds))

function frac(r: RunningCue | undefined) {
  return r?.duration ? Math.min(1, r.elapsed / r.duration) : 0
}
function length(cue: Cue) {
  return isMediaCue(cue) ? mediaLength(cue) : 0
}

function ensureActive() {
  if (show.activeList.id !== props.list.id) show.setActiveList(props.list.id)
}

/** right-click on a slot: its cue is selected, then its menu */
function onCellMenu(e: MouseEvent, cell: { r: number; c: number; cue?: Cue | null }) {
  ensureActive()
  if (cell.cue && !show.selectedIds.includes(cell.cue.id)) show.select(cell.cue.id)
  openContextMenu(e, cartMenu(props.list, cell))
}

// press = play (show mode, or anywhere with the ▶ button); held for 3 s it loops;
// release = second trigger if "on release"
let pressed: Cue | null = null
function press(cue: Cue) {
  pressed = cue
  transport.pressCue(cue)
}

/**
 * Full-size cart in edit mode: click selects (inspector) and drags.
 * Docked (compact) cart, or show mode: click plays, release = "on release" trigger.
 * Empty cell (edit mode): quick file pick straight into this cart, no list switch.
 */
const playOnClick = computed(() => props.compact || !show.canEdit)

async function onCellDown(e: MouseEvent, cell: { r: number; c: number; cue: Cue | undefined }) {
  if (e.button !== 0) return
  if (!cell.cue) {
    if (!show.canEdit) return
    const files = await pickMediaFiles('any', false)
    const added = show.addMediaToCart(props.list, files, { r: cell.r, c: cell.c })
    if (added.length && !props.compact) show.selectedIds = added.map((c) => c.id)
    return
  }
  if (playOnClick.value) {
    press(cell.cue)
  } else {
    ensureActive()
    show.select(cell.cue.id)
    startDrag(e, cell.cue)
  }
}

function onCellUp() {
  if (pressed) transport.releaseCue(pressed)
  pressed = null
}
onBeforeUnmount(onCellUp)

// ---------- drag between cells (edit mode) ----------
const dragging = ref<string | null>(null)
const over = ref<string | null>(null)
let moved = false
const cellDrag = useWindowDrag()

function startDrag(e: MouseEvent, cue: Cue) {
  dragging.value = cue.id
  moved = false
  const sx = e.clientX
  const sy = e.clientY
  const move = (ev: MouseEvent) => {
    if (Math.abs(ev.clientX - sx) + Math.abs(ev.clientY - sy) > 6) moved = true
    const el = (document.elementFromPoint(ev.clientX, ev.clientY) as HTMLElement | null)?.closest<HTMLElement>('[data-cell]')
    over.value = el?.dataset.cell ?? null
  }
  cellDrag.follow(move, () => {
    if (moved && over.value) {
      const [r, c] = over.value.split(',').map(Number)
      show.moveInCart(cue.id, r, c)
    }
    dragging.value = null
    over.value = null
  })
}

/** the select gives the focus back, so the hotkeys keep playing the cart */
function setTransition(e: Event) {
  const el = e.target as HTMLSelectElement
  props.list.transition = el.value as TransitionMode
  el.blur()
}

function resize(rows: number, cols: number) {
  ensureActive()
  show.resizeCart(rows, cols)
}
</script>

<template>
  <section class="panel cart" :class="{ compact }">
    <div class="panel-head">
      <slot name="title">
        <span>{{ list.name }}</span>
      </slot>
      <div class="spacer"></div>
      <label v-if="show.canEdit" class="bus-default muted" :title="t('cart.transitionTitle')">
        <span v-if="!compact">{{ t('insp.transition') }}</span>
        <select :value="defaultTransition(list, show.show.settings)" :aria-label="t('cart.transitionTitle')" @change="setTransition">
          <option v-for="k in TRANSITION_MODES" :key="k" :value="k">{{ transitionLabel(k) }}</option>
        </select>
      </label>
      <template v-if="show.canEdit && !compact">
        <label class="bus-default muted" :title="t('bus.listDefaultTitle')">
          {{ t('bus.listDefault') }}
          <BusSelect :model-value="list.bus" @update:model-value="(v) => (list.bus = v as BusId)" />
        </label>
        <label class="bus-default muted" :title="t('video.listDefaultTitle')">
          {{ t('video.listDefault') }}
          <ListVideoSelect :list="list" />
        </label>
        <span class="muted">{{ t('cart.grid') }}</span>
        <input class="num" type="number" min="1" max="15" :value="list.rows" @change="resize(+($event.target as HTMLInputElement).value, list.cols)" :title="t('cart.rows')" />
        ×
        <input class="num" type="number" min="1" max="15" :value="list.cols" @change="resize(list.rows, +($event.target as HTMLInputElement).value)" :title="t('cart.cols')" />
      </template>
    </div>
    <div class="grid" :style="{ gridTemplateColumns: `repeat(${list.cols}, 1fr)`, gridTemplateRows: compact ? `repeat(${list.rows}, minmax(40px, 1fr))` : `repeat(${list.rows}, 1fr)` }">
      <div
        v-for="cell in cells"
        :key="cell.r + ',' + cell.c"
        :data-cell="cell.r + ',' + cell.c"
        :data-list="list.id"
        class="cell"
        :class="{
          empty: !cell.cue,
          playing: cell.cue && !!cell.run,
          selected: cell.cue && selectedSet.has(cell.cue.id),
          over: over === cell.r + ',' + cell.c,
          dragging: cell.cue && dragging === cell.cue.id,
          broken: cell.cue && show.issues.has(cell.cue.id),
          disarmed: cell.cue && !show.isArmed(cell.cue),
        }"
        :style="{ '--c': cell.cue?.color || '#3a3f4b', '--p': cell.cue ? frac(cell.run) : 0 }"
        @mousedown="onCellDown($event, cell)"
        @contextmenu="onCellMenu($event, cell)"
        @mouseup="onCellUp()"
        @mouseleave="onCellUp()"
        :title="cell.cue ? (show.isArmed(cell.cue) ? '' : t('cart.disarmed') + ' — ') + (cell.cue.notes || cell.cue.name) : show.canEdit ? t('cart.emptyTitle') : ''"
      >
        <template v-if="cell.cue">
          <span class="fill"></span>
          <span class="top">
            <span class="ico"><CueTypeIcon :type="cell.cue.type" /></span>
            <span class="label">{{ cell.cue.name }}</span>
            <button v-if="!playOnClick" class="play" @mousedown.left.stop="press(cell.cue)" :title="t('cart.play')" :aria-label="t('cart.play')"><Play :size="13" fill="currentColor" /></button>
          </span>
          <span class="meta">
            <CircleOff v-if="!show.isArmed(cell.cue)" :size="12" />
            <kbd v-if="cell.cue.triggers.hotkey">{{ hotkeyLabel(cell.cue.triggers.hotkey) }}</kbd>
            <span class="mono" v-if="cell.run && cell.run.duration">-{{ formatTime(Math.max(0, cell.run.duration - cell.run.elapsed), false) }}</span>
            <span class="mono" v-else-if="length(cell.cue)">{{ formatTime(length(cell.cue), false) }}</span>
            <Repeat v-if="cell.run?.loop || (isMediaCue(cell.cue) && cell.cue.playCount === 0)" :size="12" />
            <CircleX v-if="show.issues.has(cell.cue.id)" class="x" :size="13" />
          </span>
        </template>
        <Plus v-else-if="show.canEdit" class="plus" :size="16" />
      </div>
    </div>
  </section>
</template>

<style scoped>
.cart {
  flex: 1;
  min-width: 0;
}
.num {
  width: 52px;
  padding: 2px 4px;
}
.grid {
  flex: 1;
  display: grid;
  gap: 6px;
  padding: 8px;
  overflow: auto;
}
/* docked: the rows share the dock height (min 40px each, then it scrolls) so a 4-row cart fits */
.compact .grid {
  gap: 4px;
  padding: 6px;
}
.compact .cell {
  min-height: 0;
  padding: 3px 8px;
}
.cell {
  position: relative;
  overflow: hidden;
  min-height: 54px;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  padding: 6px 8px;
  border-radius: 6px;
  background: color-mix(in srgb, var(--c) 35%, var(--bg-3));
  border: 1px solid color-mix(in srgb, var(--c) 70%, var(--line));
  cursor: pointer;
  user-select: none;
}
.cell:hover {
  filter: brightness(1.15);
}
.cell.empty {
  background: var(--bg);
  border-style: dashed;
  color: var(--text-3);
  align-items: center;
  justify-content: center;
}
.cell.playing {
  border-color: #7dffb0;
  box-shadow: 0 0 0 1px #7dffb0 inset;
}
.cell.selected {
  outline: 2px solid var(--accent);
  outline-offset: 1px;
}
.cell.over {
  outline: 2px dashed var(--accent);
}
.cell.dragging {
  opacity: 0.5;
}
.cell.broken {
  border-color: var(--stop);
}
.cell.disarmed {
  opacity: 0.45;
}
.fill {
  position: absolute;
  inset: 0;
  width: calc(var(--p) * 100%);
  background: rgba(255, 255, 255, 0.14);
  pointer-events: none;
}
.top {
  position: relative;
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
.ico {
  font-size: 11px;
  opacity: 0.7;
}
.label {
  flex: 1;
  font-weight: 600;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.play {
  padding: 0 6px;
  font-size: 10px;
  background: rgba(0, 0, 0, 0.3);
}
.meta {
  position: relative;
  display: flex;
  gap: 6px;
  align-items: center;
  font-size: 11px;
  color: var(--text-2);
}
.x {
  color: var(--stop);
  font-weight: 700;
}
.plus {
  font-size: 18px;
}
</style>
