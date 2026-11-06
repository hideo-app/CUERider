<script setup lang="ts">
// One row of the cue list. A component of its own so the 33 ms runtime tick only re-renders the rows that are playing.
// It must stay a single <tr data-id data-group>: CueList's drag-reorder queries those, and its scoped styles reach the cells via :deep.
import { computed } from 'vue'
import { useShowStore, cueTypeLabel } from '../stores/show'
import { instanceProgress, useTransportStore } from '../stores/transport'
import type { Cue } from '../types'
import { hasTarget, isGroupCue, isMediaCue, mediaLength } from '../types'
import { formatTime } from '../utils/format'
import { TYPE_ICON } from '../utils/cueIcons'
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
  if (c.type === 'stop') return c.fadeTime
  return 0
})

const infinite = computed(() => {
  const c = props.cue
  return (isMediaCue(c) && (c.playCount === 0 || c.slices.some((s) => s.playCount < 0) || c.firstSlicePlayCount < 0)) || (c.type === 'text' && c.duration === 0)
})

const targetText = computed(() => {
  const c = props.cue
  if (isMediaCue(c)) return c.fileName || '⚠ ' + t('list.noFile')
  if (c.type === 'text') return c.text.split('\n')[0]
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
    <td class="c-num mono">{{ cue.number }}</td>
    <td class="c-type" :title="cueTypeLabel(cue.type)">{{ TYPE_ICON[cue.type] }}</td>
    <td class="c-name">
      <span class="indent"></span>
      <button v-if="isGroupCue(cue)" class="chev" @mousedown.stop @click.stop="toggleCollapse" :title="t('list.collapse')">
        {{ cue.collapsed ? '▸' : '▾' }}
      </button>
      <span>{{ cue.name }}</span>
      <span v-if="isMediaCue(cue) && cue.playCount !== 1" class="badge" :title="t('insp.playCount')">⟲{{ cue.playCount === 0 ? '' : cue.playCount }}</span>
      <span v-if="cue.triggers.wallClock.enabled" class="badge" :title="t('trig.wallClock')">⏰ {{ cue.triggers.wallClock.time }}</span>
      <span v-if="cue.triggers.midi.enabled" class="badge" title="MIDI">🎹</span>
      <span v-if="cue.notes" class="badge" :title="cue.notes">ⓘ</span>
    </td>
    <td class="c-target muted">{{ targetText }}</td>
    <td class="c-time mono muted">{{ cue.preWait ? formatTime(cue.preWait) : '' }}</td>
    <td class="c-time mono">
      <template v-if="remaining !== null">-{{ formatTime(remaining) }}</template>
      <template v-else-if="infinite">∞</template>
      <template v-else>{{ duration ? formatTime(duration) : '' }}</template>
    </td>
    <td class="c-time mono muted">
      {{
        cue.continueMode === 'auto-continue' && cue.postWait
          ? formatTime(cue.postWait)
          : cue.continueMode === 'auto-follow' && duration
            ? formatTime(duration)
            : ''
      }}
    </td>
    <td class="c-cont" :title="contTitle(cue.continueMode)">{{ CONT_ICON[cue.continueMode] }}</td>
    <td class="c-key"><kbd v-if="cue.triggers.hotkey">{{ cue.triggers.hotkey }}</kbd></td>
  </tr>
</template>
