<script setup lang="ts">
// One row of the cue list. A component of its own so the 33 ms runtime tick only re-renders the rows that are playing.
// It must stay a single <tr data-id data-group>: CueList's drag-reorder queries those, and its scoped styles reach the cells via :deep.
import { computed, nextTick, ref, watch } from 'vue'
import { useShowStore, cueTypeLabel, type InlineField } from '../stores/show'
import { instanceProgress, useTransportStore } from '../stores/transport'
import type { Cue } from '../types'
import { hasTarget, isGroupCue, isMediaCue, mediaLength } from '../types'
import { formatTime, parseTime } from '../utils/format'
import { TYPE_ICON } from '../utils/cueIcons'
import { canHold, describeMidi } from '../engine/midi'
import { currentLoudness } from '../model/loudness'
import { t, type MessageKey } from '../i18n'

const props = defineProps<{
  cue: Cue
  depth: number
  selected: boolean
  editable: boolean
  /** drop indicator while reordering onto this row */
  dropWhere: 'before' | 'after' | 'inside' | null
}>()
/**
 * dragStart: grip pressed (drag right away).
 * rowPress: row pressed elsewhere: CueList starts a drag once the mouse moves; `deferSelect`
 * = plain click on an already selected row, so a multi-selection survives until mouseup.
 */
const emit = defineEmits<{ dragStart: [e: MouseEvent]; rowPress: [e: MouseEvent, deferSelect: boolean] }>()

const show = useShowStore()
const transport = useTransportStore()

const CONT_ICON = { none: '', 'auto-continue': '↓', 'auto-follow': '⤵' }
const contTitle = (m: Cue['continueMode']) => (m === 'none' ? '' : t(m === 'auto-continue' ? 'list.autoContinueTitle' : 'list.autoFollowTitle'))

const inst = computed(() => transport.runningByRef.get(props.cue.id))

const duration = computed(() => {
  const c = props.cue
  if (isMediaCue(c)) {
    const once = mediaLength(c)
    return c.playCount > 1 ? once * c.playCount : once
  }
  if (c.type === 'fade' || c.type === 'wait' || c.type === 'text') return c.duration
  if (c.type === 'midi' && c.hold && canHold(c.kind)) return c.duration
  if (c.type === 'stop') return c.fadeTime
  return 0
})

const infinite = computed(() => {
  const c = props.cue
  return (isMediaCue(c) && (c.playCount === 0 || c.slices.some((s) => s.playCount < 0) || c.firstSlicePlayCount < 0)) || (c.type === 'text' && c.duration === 0) || (c.type === 'midi' && c.hold && canHold(c.kind) && c.duration === 0)
})

const targetText = computed(() => {
  const c = props.cue
  if (isMediaCue(c)) return c.fileName || '⚠ ' + t('list.noFile')
  if (c.type === 'text') return c.text.split('\n')[0]
  if (c.type === 'midi') return describeMidi(c) + (c.hold && canHold(c.kind) ? ' · ⇥' : '')
  if (c.type === 'network') return c.protocol === 'osc' ? `${c.host}:${c.port} ${c.address} ${c.args}` : `${c.method} ${c.url}`
  if (isGroupCue(c)) return t(`group.mode.${c.mode}` as MessageKey)
  if (hasTarget(c)) {
    const id = show.targetOf(c)
    if (!id) return c.type === 'stop' || c.type === 'pause' ? t('list.everything') : '⚠ ' + t('list.noTarget')
    const target = show.cueById(id)
    return target ? `→ ${target.number} ${target.name}` : '⚠ ' + t('list.targetMissing')
  }
  return ''
})

/** file loudness in the tooltip of the File column */
const loudnessTitle = computed(() => {
  const c = props.cue
  if (!isMediaCue(c)) return undefined
  const m = currentLoudness(c)
  return m && m.lufs !== null ? `${c.fileName} · ${m.lufs.toFixed(1)} LUFS (${t('insp.trim')} ${c.trim > 0 ? '+' : ''}${c.trim} dB)` : c.file
})

const progress = computed(() => (inst.value ? instanceProgress(inst.value) : 0))

const remaining = computed(() => {
  const r = inst.value
  if (!r || r.state === 'prewait' || r.duration <= 0) return null
  return Math.max(0, r.duration - r.elapsed)
})

type Status = { icon: string; cls: string; title: string }
const status = computed<Status | null>(() => {
  const c = props.cue
  const r = inst.value
  if (r) {
    if (r.state === 'paused') return { icon: '❚❚', cls: 'paused', title: t('status.paused') }
    if (r.state === 'prewait') return { icon: '◷', cls: 'paused', title: t('status.prewait') }
    if (r.state === 'stopping') return { icon: '◢', cls: 'paused', title: t('status.stopping') }
    return { icon: '▶', cls: 'running', title: t('status.running') }
  }
  const issues = show.issues.get(c.id)
  if (issues?.length) return { icon: '✕', cls: 'broken', title: issues.map((i) => t(i.key, i.params)).join('\n') }
  if (transport.isLoaded(c.id)) return { icon: '●', cls: 'paused', title: t('status.loaded') }
  if (c.flagged) return { icon: '⚑', cls: 'paused', title: t('insp.flagged') }
  return null
})

function onRowDown(e: MouseEvent) {
  const mod = e.shiftKey || e.ctrlKey || e.metaKey
  const onControl = !!(e.target as HTMLElement).closest('input, select, textarea, button, [contenteditable]')
  if (e.button !== 0 || onControl || mod || !props.selected) {
    show.select(props.cue.id, e.shiftKey ? 'range' : e.ctrlKey || e.metaKey ? 'toggle' : 'single')
  }
  if (e.button === 0 && !onControl) emit('rowPress', e, !mod && props.selected)
}

// ---------- editing a cell in place (double-click, F2 for the name) ----------
const editing = computed<InlineField | null>(() => (show.inlineEdit?.id === props.cue.id ? show.inlineEdit.field : null))
const draft = ref('')
const editInput = ref<HTMLInputElement>()

const FIELDS: InlineField[] = ['number', 'name', 'preWait', 'duration', 'postWait']
function canEditField(f: InlineField): boolean {
  const c = props.cue
  if (!props.editable) return false
  if (f === 'duration') return c.type === 'wait' || c.type === 'fade' || c.type === 'text' || (c.type === 'midi' && c.hold)
  if (f === 'postWait') return c.continueMode === 'auto-continue' && show.activeList.kind === 'list'
  return true
}

function startEdit(f: InlineField) {
  if (canEditField(f)) show.inlineEdit = { id: props.cue.id, field: f }
}

function initial(f: InlineField): string {
  const c = props.cue
  if (f === 'number') return c.number
  if (f === 'name') return c.name
  if (f === 'duration') return 'duration' in c ? formatTime(c.duration) : ''
  return formatTime(c[f])
}

watch(
  editing,
  async (f) => {
    if (!f) return
    draft.value = initial(f)
    await nextTick()
    editInput.value?.focus()
    editInput.value?.select()
  },
  { immediate: true },
)

/** writes the draft; false = refused (number already used) */
function apply(f: InlineField): boolean {
  const c = props.cue
  const v = draft.value
  if (f === 'number') {
    const n = v.trim()
    if (show.isNumberTaken(n, c.id)) {
      show.lastError = `${n}: ${t('insp.numberTaken')}`
      return false
    }
    c.number = n
  } else if (f === 'name') c.name = v
  else {
    const sec = Math.max(0, parseTime(v || '0'))
    if (f === 'duration') {
      if ('duration' in c) c.duration = sec
    } else c[f] = sec
  }
  return true
}

/** blur of the cell `f`: ignored once that cell is no longer the one being edited (Esc, Tab) */
function commit(f: InlineField) {
  if (editing.value !== f) return
  apply(f)
  show.inlineEdit = null
}

function onEditKey(e: KeyboardEvent) {
  const f = editing.value
  if (!f) return
  if (e.key === 'Enter') commit(f)
  else if (e.key === 'Escape') show.inlineEdit = null
  else if (e.key === 'Tab') {
    // Tab / Shift+Tab: save and edit the next / previous cell of this row
    e.preventDefault()
    if (!apply(f)) return
    const order = e.shiftKey ? [...FIELDS].reverse() : FIELDS
    const next = order.slice(order.indexOf(f) + 1).find(canEditField)
    show.inlineEdit = next ? { id: props.cue.id, field: next } : null
  } else return
  e.stopPropagation()
}

function toggleCollapse() {
  if (isGroupCue(props.cue)) props.cue.collapsed = !props.cue.collapsed
}
</script>

<template>
  <tr
    :data-id="cue.id"
    :data-group="cue.type === 'group' ? '1' : '0'"
    :class="{
      selected,
      playhead: show.playheadId === cue.id,
      running: !!inst,
      prewait: inst?.state === 'prewait',
      disarmed: !show.isArmed(cue),
      memo: cue.type === 'memo',
      child: depth > 0,
      group: cue.type === 'group',
      ['drop-' + dropWhere]: !!dropWhere,
    }"
    :style="{ '--cue-color': cue.color || 'transparent', '--progress': progress, '--depth': depth }"
    @mousedown="onRowDown"
    @dblclick="show.setPlayhead(cue.id)"
  >
    <td class="c-grip" @mousedown.stop="emit('dragStart', $event)" :title="t('list.dragTitle')">{{ editable ? '⋮⋮' : '' }}</td>
    <td class="c-ph" @mousedown.stop="show.setPlayhead(cue.id)" :title="t('list.setPlayhead')">
      <span v-if="show.playheadId === cue.id" class="ph">▶</span>
    </td>
    <td class="c-st">
      <span v-if="status" :class="'st ' + status.cls" :title="status.title">{{ status.icon }}</span>
    </td>
    <td class="c-num mono" @dblclick.stop="startEdit('number')">
      <input v-if="editing === 'number'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('number')" @keydown="onEditKey" />
      <template v-else>{{ cue.number }}</template>
    </td>
    <td class="c-type" :title="cueTypeLabel(cue.type)">{{ TYPE_ICON[cue.type] }}</td>
    <td class="c-name">
      <span class="indent"></span>
      <button v-if="isGroupCue(cue)" class="chev" @mousedown.stop @click.stop="toggleCollapse" :title="t('list.collapse')">
        {{ cue.collapsed ? '▸' : '▾' }}
      </button>
      <input v-if="editing === 'name'" ref="editInput" v-model="draft" class="cell-edit name-edit" @blur="commit('name')" @keydown="onEditKey" />
      <span v-else @dblclick.stop="startEdit('name')">{{ cue.name }}</span>
      <span v-if="isMediaCue(cue) && cue.playCount !== 1" class="badge" :title="t('insp.playCount')">⟲{{ cue.playCount === 0 ? '' : cue.playCount }}</span>
      <span v-if="cue.triggers.wallClock.enabled" class="badge" :title="t('trig.wallClock')">⏰ {{ cue.triggers.wallClock.time }}</span>
      <span v-if="cue.triggers.midi.enabled" class="badge" title="MIDI">🎹</span>
      <span v-if="cue.notes" class="badge" :title="cue.notes">ⓘ</span>
    </td>
    <td class="c-target muted" :title="loudnessTitle">{{ targetText }}</td>
    <td class="c-time mono muted" @dblclick.stop="startEdit('preWait')">
      <input v-if="editing === 'preWait'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('preWait')" @keydown="onEditKey" />
      <template v-else>{{ cue.preWait ? formatTime(cue.preWait) : '' }}</template>
    </td>
    <td class="c-time mono" @dblclick="canEditField('duration') && ($event.stopPropagation(), startEdit('duration'))">
      <input v-if="editing === 'duration'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('duration')" @keydown="onEditKey" />
      <template v-else-if="remaining !== null">-{{ formatTime(remaining) }}</template>
      <template v-else-if="infinite">∞</template>
      <template v-else>{{ duration ? formatTime(duration) : '' }}</template>
    </td>
    <td class="c-time mono muted" @dblclick="canEditField('postWait') && ($event.stopPropagation(), startEdit('postWait'))">
      <input v-if="editing === 'postWait'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('postWait')" @keydown="onEditKey" />
      <template v-else>{{
        cue.continueMode === 'auto-continue' && cue.postWait
          ? formatTime(cue.postWait)
          : cue.continueMode === 'auto-follow' && duration
            ? formatTime(duration)
            : ''
      }}</template>
    </td>
    <td class="c-cont" :title="contTitle(cue.continueMode)">{{ CONT_ICON[cue.continueMode] }}</td>
    <td class="c-key"><kbd v-if="cue.triggers.hotkey">{{ cue.triggers.hotkey }}</kbd></td>
  </tr>
</template>
