<script setup lang="ts">
import { hotkeyLabel } from '../utils/keyLabels'
// One row of the cue list. A component of its own so the 33 ms runtime tick only re-renders the rows that are playing.
// It must stay a single <tr data-id data-group>: CueList's drag-reorder queries those, and its scoped styles reach the cells via :deep.
import { computed, nextTick, ref, watch, type Component } from 'vue'
import { AlarmClock, ArrowDown, Network, Infinity as InfinityIcon, ArrowRight, ChevronDown, ChevronRight, CircleDot, Download, CircleOff, CircleX, Clock, CornerDownRight, Flag, GripVertical, Info, Pause, Piano, Play, Repeat, TrendingDown, TriangleAlert } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel, type InlineField } from '../stores/show'
import { instanceProgress, useTransportStore } from '../stores/transport'
import type { Cue } from '../types'
import { hasTarget, isGroupCue, isMediaCue } from '../types'
import { formatTime, parseTime } from '../utils/format'
import CueTypeIcon from './CueTypeIcon.vue'
import { cueEndless, cueLength } from '../model/length'
import { canHold, describeMidiCue } from '../engine/midi'
import { currentLoudness } from '../model/loudness'
import { t, type MessageKey } from '../i18n'
import { jobOfCue, siteOf } from '../engine/webMedia'
import { openWebLink } from '../platform'
import { Globe, Instagram, Music2, Youtube } from 'lucide-vue-next'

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
/** double-click starts the list from this cue (Settings); the name is then renamed with F2 / the Inspector */
const quickGo = computed(() => show.show.settings.goOnDoubleClick)
function onRowDblClick() {
  if (quickGo.value) transport.goFrom(props.cue.id)
  else show.setPlayhead(props.cue.id)
}

const CONT_ICON: Record<Cue['continueMode'], Component | null> = { none: null, 'auto-continue': ArrowDown, 'auto-follow': CornerDownRight }
const contTitle = (m: Cue['continueMode']) => (m === 'none' ? '' : t(m === 'auto-continue' ? 'list.autoContinueTitle' : 'list.autoFollowTitle'))

const inst = computed(() => transport.runningByRef.get(props.cue.id))

const duration = computed(() => cueLength(props.cue))
const infinite = computed(() => cueEndless(props.cue))

/** File / Target column: text plus an optional leading icon */
const target = computed<{ text: string; icon?: Component; warn?: boolean }>(() => {
  const c = props.cue
  if (isMediaCue(c)) return c.fileName ? { text: c.fileName } : { text: t('list.noFile'), icon: TriangleAlert, warn: true }
  if (c.type === 'text') return { text: c.text.split('\n')[0] }
  if (c.type === 'midi') return { text: describeMidiCue(c) + (c.hold && canHold(c.kind) ? ` · ${t('midiOut.held')}` : '') }
  if (c.type === 'mic') return c.input && show.inputName(c.input) ? { text: show.inputName(c.input) } : { text: t('mic.noInput'), icon: TriangleAlert, warn: true }
  if (c.type === 'timecode') return { text: `${c.mode.toUpperCase()} ${c.start} · ${c.fps === 29.97 ? '29.97 DF' : c.fps}` }
  if (c.type === 'network') return { text: c.protocol === 'osc' ? `${c.host}:${c.port} ${c.address} ${c.args}` : c.protocol === 'udp' ? `${c.host}:${c.port} "${c.text}"` : `${c.method} ${c.url}` }
  if (isGroupCue(c)) return { text: t(`group.mode.${c.mode}` as MessageKey) }
  if (hasTarget(c)) {
    const id = show.targetOf(c)
    if (!id) return c.type === 'stop' || c.type === 'pause' ? { text: t('list.everything') } : { text: t('list.noTarget'), icon: TriangleAlert, warn: true }
    const cue = show.cueById(id)
    return cue ? { text: `${cue.number} ${cue.name}`, icon: ArrowRight } : { text: t('list.targetMissing'), icon: TriangleAlert, warn: true }
  }
  return { text: '' }
})

/** file loudness in the tooltip of the File column */
const loudnessTitle = computed(() => {
  const c = props.cue
  if (!isMediaCue(c)) return undefined
  const m = currentLoudness(c)
  return m && m.lufs !== null ? `${c.fileName} · ${m.lufs.toFixed(1)} LUFS (${t('insp.trim')} ${c.trim > 0 ? '+' : ''}${c.trim} dB)` : c.file
})

/** its file being downloaded from a web page (queued or running) */
const download = computed(() => {
  const c = props.cue
  return isMediaCue(c) ? jobOfCue(c) : undefined
})
/** a cue downloaded from a web page: its site's icon opens the page in the browser */
const web = computed(() => (isMediaCue(props.cue) ? props.cue.webSource : undefined))
// lucide has no TikTok mark: a note stands for it
const SITE_ICONS = { instagram: Instagram, youtube: Youtube, tiktok: Music2, other: Globe }
const webSite = computed(() => (web.value ? siteOf(web.value.url) : 'other'))
const webIcon = computed(() => SITE_ICONS[webSite.value])
function openSource() {
  if (web.value) void openWebLink(web.value.url).catch((e) => (show.lastError = String((e as Error)?.message ?? e)))
}
const progress = computed(() => (inst.value ? instanceProgress(inst.value) : download.value ? download.value.percent / 100 : 0))

const remaining = computed(() => {
  const r = inst.value
  if (!r || r.state === 'prewait' || r.duration <= 0) return null
  return Math.max(0, r.duration - r.elapsed)
})

type Status = { icon: Component; cls: string; title: string; fill?: boolean }
const status = computed<Status | null>(() => {
  const c = props.cue
  const r = inst.value
  if (r) {
    if (r.state === 'paused') return { icon: Pause, cls: 'paused', title: t('status.paused'), fill: true }
    if (r.state === 'prewait') return { icon: Clock, cls: 'paused', title: t('status.prewait') }
    if (r.state === 'stopping') return { icon: TrendingDown, cls: 'paused', title: t('status.stopping') }
    return { icon: Play, cls: 'running', title: t('status.running'), fill: true }
  }
  // downloading: the file is on its way, not missing
  const d = download.value
  if (d) return { icon: Download, cls: 'downloading', title: d.state === 'queued' ? t('web.queued') : t('web.downloading', { p: d.percent.toFixed(0) }) }
  const issues = show.issues.get(c.id)
  if (issues?.length) return { icon: CircleX, cls: 'broken', title: issues.map((i) => t(i.key, i.params)).join('\n') }
  if (!show.isArmed(c)) return { icon: CircleOff, cls: 'disarmed', title: t('status.disarmed') }
  if (transport.isLoaded(c.id)) return { icon: CircleDot, cls: 'paused', title: t('status.loaded') }
  if (c.flagged) return { icon: Flag, cls: 'paused', title: t('insp.flagged') }
  return null
})

function onRowDown(e: MouseEvent) {
  const mod = e.shiftKey || e.ctrlKey || e.metaKey
  const onControl = !!(e.target as HTMLElement).closest('input, select, textarea, button, [contenteditable]')
  const menuOnSelection = e.button === 2 && !mod && props.selected
  if (!menuOnSelection && (e.button !== 0 || onControl || mod || !props.selected)) {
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
  if (f === 'duration') return c.type === 'wait' || c.type === 'fade' || c.type === 'text' || (c.type === 'midi' && c.hold) || c.type === 'timecode' || c.type === 'mic'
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
    // the cell can be hidden (narrow list hides pre/post-wait): end the edit rather than leave an unfocusable input
    if (editInput.value && !editInput.value.offsetParent) {
      show.inlineEdit = null
      return
    }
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
      downloading: !inst && !!download,
      disarmed: !show.isArmed(cue),
      memo: cue.type === 'memo',
      child: depth > 0,
      group: cue.type === 'group',
      ['drop-' + dropWhere]: !!dropWhere,
    }"
    :style="{ '--cue-color': cue.color || 'transparent', '--progress': progress, '--depth': depth }"
    @mousedown="onRowDown"
    @dblclick="onRowDblClick"
  >
    <td class="c-grip" @mousedown.stop="emit('dragStart', $event)" :title="editable ? t('list.dragTitle') : undefined"><GripVertical v-if="editable" :size="14" /></td>
    <td class="c-ph" @mousedown.stop="show.setPlayhead(cue.id)" :title="t('list.setPlayhead')">
      <Play v-if="show.playheadId === cue.id" class="ph" :size="13" fill="currentColor" />
    </td>
    <td class="c-st">
      <span v-if="status" :class="'st ' + status.cls" :title="status.title"><component :is="status.icon" :size="13" :fill="status.fill ? 'currentColor' : 'none'" /></span>
    </td>
    <td class="c-num mono" @dblclick.stop="startEdit('number')">
      <input v-if="editing === 'number'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('number')" @keydown="onEditKey" />
      <template v-else>{{ cue.number }}</template>
    </td>
    <td class="c-type" :title="cueTypeLabel(cue.type)"><CueTypeIcon :type="cue.type" /></td>
    <td class="c-name">
      <span class="name-line">
      <span class="indent"></span>
      <button v-if="isGroupCue(cue)" class="chev" @mousedown.stop @click.stop="toggleCollapse" :title="t('list.collapse')" :aria-label="t('list.collapse')">
        <component :is="cue.collapsed ? ChevronRight : ChevronDown" :size="14" />
      </button>
      <input v-if="editing === 'name'" ref="editInput" v-model="draft" class="cell-edit name-edit" @blur="commit('name')" @keydown="onEditKey" />
      <span v-else class="nm" :title="cue.name" @dblclick.stop="quickGo ? onRowDblClick() : startEdit('name')">{{ cue.name }}</span>
      <button
        v-if="web"
        class="src-link"
        :class="'site-' + webSite"
        :title="t('web.openSource', { site: web.site || web.url })"
        :aria-label="t('web.openSource', { site: web.site || web.url })"
        @mousedown.stop
        @dblclick.stop
        @click.stop="openSource"
      >
        <component :is="webIcon" :size="12" />
      </button>
      <span v-if="isMediaCue(cue) && cue.playCount !== 1" class="badge" :title="t('insp.playCount')"><Repeat :size="12" />{{ cue.playCount === 0 ? '' : cue.playCount }}</span>
      <span v-if="cue.triggers.wallClock.enabled" class="badge" :title="t('trig.wallClock')"><AlarmClock :size="12" /> {{ cue.triggers.wallClock.time }}</span>
      <span v-if="cue.triggers.midi.enabled" class="badge" title="MIDI"><Piano :size="12" /></span>
      <span v-if="cue.triggers.timecode.enabled" class="badge mono" :title="t('trig.timecode')"><Clock :size="12" /> {{ cue.triggers.timecode.time }}</span>
      <span v-if="cue.triggers.network.enabled && cue.triggers.network.address" class="badge" :title="t('trig.network') + ': ' + cue.triggers.network.address"><Network :size="12" /></span>
      <span v-if="cue.notes" class="badge" :title="cue.notes"><Info :size="12" /></span>
      </span>
    </td>
    <td class="c-target muted" :class="{ warn: target.warn }" :title="loudnessTitle ?? target.text">
      <component v-if="target.icon" :is="target.icon" class="t-ico" :size="12" />{{ target.text }}
    </td>
    <td class="c-time c-pre mono muted" @dblclick.stop="startEdit('preWait')">
      <input v-if="editing === 'preWait'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('preWait')" @keydown="onEditKey" />
      <template v-else>{{ cue.preWait ? formatTime(cue.preWait) : '' }}</template>
    </td>
    <td class="c-time mono" @dblclick="canEditField('duration') && ($event.stopPropagation(), startEdit('duration'))">
      <input v-if="editing === 'duration'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('duration')" @keydown="onEditKey" />
      <template v-else-if="remaining !== null">-{{ formatTime(remaining) }}</template>
      <InfinityIcon v-else-if="infinite" :size="15" />
      <template v-else>{{ duration ? formatTime(duration) : '' }}</template>
    </td>
    <td class="c-time c-post mono muted" @dblclick="canEditField('postWait') && ($event.stopPropagation(), startEdit('postWait'))">
      <input v-if="editing === 'postWait'" ref="editInput" v-model="draft" class="cell-edit mono" @blur="commit('postWait')" @keydown="onEditKey" />
      <template v-else>{{
        cue.continueMode === 'auto-continue' && cue.postWait
          ? formatTime(cue.postWait)
          : cue.continueMode === 'auto-follow' && duration
            ? formatTime(duration)
            : ''
      }}</template>
    </td>
    <td class="c-cont" :title="contTitle(cue.continueMode)"><component v-if="CONT_ICON[cue.continueMode]" :is="CONT_ICON[cue.continueMode]!" :size="14" /></td>
    <td class="c-key"><kbd v-if="cue.triggers.hotkey">{{ hotkeyLabel(cue.triggers.hotkey) }}</kbd></td>
  </tr>
</template>
