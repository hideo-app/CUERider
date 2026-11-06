<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { useShowStore, cueTypeLabel } from '../stores/show'
import { useTransportStore } from '../stores/transport'
import type { Cue, CueType } from '../types'
import { hasTarget, isGroupCue, isMediaCue } from '../types'
import { formatTime } from '../utils/format'
import { TYPE_ICON } from '../utils/cueIcons'
import { pickMediaFiles } from '../platform'
import { t, type MessageKey } from '../i18n'
import CueTypeMenu from './CueTypeMenu.vue'

const show = useShowStore()
const transport = useTransportStore()
const emit = defineEmits<{ renumber: [] }>()

const CONT_ICON = { none: '', 'auto-continue': '↓', 'auto-follow': '⤵' }
const contTitle = (m: Cue['continueMode']) => (m === 'none' ? '' : t(m === 'auto-continue' ? 'list.autoContinueTitle' : 'list.autoFollowTitle'))

function cueDuration(c: Cue): number {
  if (isMediaCue(c)) {
    const end = c.endAt > 0 ? c.endAt : c.fileDuration
    const once = Math.max(0, end - c.startAt) / (c.rate || 1)
    return c.playCount > 1 ? once * c.playCount : once
  }
  if (c.type === 'fade' || c.type === 'wait' || c.type === 'text') return c.duration
  if (c.type === 'stop') return c.fadeTime
  return 0
}

function isInfinite(c: Cue): boolean {
  return (isMediaCue(c) && (c.playCount === 0 || c.slices.some((s) => s.playCount < 0) || c.firstSlicePlayCount < 0)) || (c.type === 'text' && c.duration === 0)
}

function targetText(c: Cue): string {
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
}

function progress(c: Cue): number {
  const r = transport.runningByRef.get(c.id)
  if (!r) return 0
  if (r.state === 'prewait') return r.prewaitDuration ? r.prewaitElapsed / r.prewaitDuration : 0
  return r.duration ? Math.min(1, r.elapsed / r.duration) : 0
}

function remaining(c: Cue): number | null {
  const r = transport.runningByRef.get(c.id)
  if (!r || r.state === 'prewait' || r.duration <= 0) return null
  return Math.max(0, r.duration - r.elapsed)
}

type Status = { icon: string; cls: string; title: string }
function status(c: Cue): Status | null {
  const r = transport.runningByRef.get(c.id)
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
}

function onRowDown(e: MouseEvent, c: Cue) {
  show.select(c.id, e.shiftKey ? 'range' : e.ctrlKey || e.metaKey ? 'toggle' : 'single')
}

async function addMedia(kind: 'audio' | 'video') {
  const files = await pickMediaFiles(kind)
  if (files.length) show.addMediaFiles(files, kind)
}

function addType(type: CueType) {
  if (type === 'audio' || type === 'video') return addMedia(type)
  if (type === 'group' && show.selectedIds.length) show.groupSelected()
  else show.addCue(type)
}

function toggleCollapse(c: Cue) {
  if (isGroupCue(c)) c.collapsed = !c.collapsed
}

// ---------- pointer-based reordering (HTML5 DnD conflicts with OS file drop in WebView2) ----------
const body = ref<HTMLElement>()
const dragIds = ref<string[] | null>(null)
const drop = ref<{ id: string; where: 'before' | 'after' | 'inside' } | null>(null)

function startDrag(e: MouseEvent, c: Cue) {
  if (!show.canEdit) return
  e.preventDefault()
  if (!show.selectedIds.includes(c.id)) show.select(c.id)
  dragIds.value = [...show.selectedIds]
  window.addEventListener('mousemove', onDragMove)
  window.addEventListener('mouseup', endDrag, { once: true })
}

function onDragMove(e: MouseEvent) {
  const rowsEl = body.value?.querySelectorAll<HTMLElement>('tr[data-id]')
  if (!rowsEl?.length) return
  for (const r of rowsEl) {
    const rect = r.getBoundingClientRect()
    if (e.clientY < rect.bottom) {
      const y = (e.clientY - rect.top) / rect.height
      const isGroup = r.dataset.group === '1'
      drop.value = { id: r.dataset.id!, where: isGroup && y > 0.3 && y < 0.7 ? 'inside' : y < 0.5 ? 'before' : 'after' }
      return
    }
  }
  drop.value = { id: rowsEl[rowsEl.length - 1].dataset.id!, where: 'after' }
}

function endDrag() {
  window.removeEventListener('mousemove', onDragMove)
  if (dragIds.value && drop.value && !dragIds.value.includes(drop.value.id)) show.moveCues(dragIds.value, drop.value.id, drop.value.where)
  dragIds.value = null
  drop.value = null
}

const editable = computed(() => show.canEdit)

// keep playhead row visible
watch(
  () => show.playheadId,
  async (id) => {
    await nextTick()
    body.value?.querySelector(`tr[data-id="${id}"]`)?.scrollIntoView({ block: 'nearest' })
  },
)
</script>

<template>
  <section class="panel cuelist">
    <div class="panel-head toolbar">
      <span class="count muted">{{ t('list.count', { n: show.rows.length }) }}</span>
      <div class="spacer"></div>
      <template v-if="editable">
        <button @click="addType('audio')" :title="t('list.addAudio') + ' (Ctrl+1)'">♪ {{ cueTypeLabel('audio') }}</button>
        <button @click="addType('video')" :title="t('list.addVideo') + ' (Ctrl+3)'">▶ {{ cueTypeLabel('video') }}</button>
        <button @click="addType('group')" :title="t('list.addGroup') + ' (Ctrl+0)'">▣ {{ cueTypeLabel('group') }}</button>
        <button @click="addType('fade')" :title="t('list.addFade') + ' (Ctrl+7)'">◢ {{ cueTypeLabel('fade') }}</button>
        <CueTypeMenu @pick="addType" />
        <span class="sep"></span>
        <button class="icon" :disabled="!show.selectedIds.length" @click="show.duplicateSelected()" :title="t('list.duplicate') + ' (Ctrl+D)'">⧉</button>
        <button class="icon" :disabled="!show.selectedIds.length" @click="show.ungroupSelected()" :title="t('list.ungroup')">⊟</button>
        <button class="icon" :disabled="!show.selectedIds.length" @click="show.deleteSelected()" :title="t('list.delete')">🗑</button>
        <button class="icon" :disabled="!show.cues.length" @click="emit('renumber')" :title="t('list.renumber') + ' (Ctrl+R)'">#↻</button>
        <span class="sep"></span>
      </template>
      <button
        class="icon toggle"
        :class="{ on: show.show.settings.autoRemovePlayed }"
        @click="show.show.settings.autoRemovePlayed = !show.show.settings.autoRemovePlayed"
        :title="t('list.autoRemoveTitle')"
      >
        {{ show.show.settings.autoRemovePlayed ? '☑' : '☐' }} {{ t('list.autoRemove') }}
      </button>
    </div>

    <div class="scroll">
      <table>
        <thead>
          <tr>
            <th class="c-grip"></th>
            <th class="c-ph"></th>
            <th class="c-st"></th>
            <th class="c-num">#</th>
            <th class="c-type"></th>
            <th class="c-name">{{ t('list.colName') }}</th>
            <th class="c-target">{{ t('list.colTarget') }}</th>
            <th class="c-time">{{ t('list.colPreWait') }}</th>
            <th class="c-time">{{ t('list.colDuration') }}</th>
            <th class="c-time">{{ t('list.colPostWait') }}</th>
            <th class="c-cont"></th>
            <th class="c-key">{{ t('list.colKey') }}</th>
          </tr>
        </thead>
        <tbody ref="body">
          <tr v-if="!show.rows.length" class="empty">
            <td colspan="12">
              {{ t('list.empty') }}
              <div class="muted">{{ t('list.emptyHint') }}</div>
            </td>
          </tr>
          <tr
            v-for="row in show.rows"
            :key="row.cue.id"
            :data-id="row.cue.id"
            :data-group="row.cue.type === 'group' ? '1' : '0'"
            :class="{
              selected: show.selectedIds.includes(row.cue.id),
              playhead: show.playheadId === row.cue.id,
              running: transport.runningByRef.has(row.cue.id),
              prewait: transport.runningByRef.get(row.cue.id)?.state === 'prewait',
              disarmed: !show.isArmed(row.cue),
              memo: row.cue.type === 'memo',
              child: row.depth > 0,
              group: row.cue.type === 'group',
              ['drop-' + drop?.where]: !!dragIds && drop?.id === row.cue.id,
            }"
            :style="{ '--cue-color': row.cue.color || 'transparent', '--progress': progress(row.cue), '--depth': row.depth }"
            @mousedown="onRowDown($event, row.cue)"
            @dblclick="show.setPlayhead(row.cue.id)"
          >
            <td class="c-grip" @mousedown.stop="startDrag($event, row.cue)" :title="t('list.dragTitle')">{{ editable ? '⋮⋮' : '' }}</td>
            <td class="c-ph" @mousedown.stop="show.setPlayhead(row.cue.id)" :title="t('list.setPlayhead')">
              <span v-if="show.playheadId === row.cue.id" class="ph">▶</span>
            </td>
            <td class="c-st">
              <span v-if="status(row.cue)" :class="'st ' + status(row.cue)!.cls" :title="status(row.cue)!.title">{{ status(row.cue)!.icon }}</span>
            </td>
            <td class="c-num mono">{{ row.cue.number }}</td>
            <td class="c-type" :title="cueTypeLabel(row.cue.type)">{{ TYPE_ICON[row.cue.type] }}</td>
            <td class="c-name">
              <span class="indent"></span>
              <button v-if="isGroupCue(row.cue)" class="chev" @mousedown.stop @click.stop="toggleCollapse(row.cue)" :title="t('list.collapse')">
                {{ row.cue.collapsed ? '▸' : '▾' }}
              </button>
              <span>{{ row.cue.name }}</span>
              <span v-if="isMediaCue(row.cue) && row.cue.playCount !== 1" class="badge" :title="t('insp.playCount')">⟲{{ row.cue.playCount === 0 ? '' : row.cue.playCount }}</span>
              <span v-if="row.cue.triggers.wallClock.enabled" class="badge" :title="t('trig.wallClock')">⏰ {{ row.cue.triggers.wallClock.time }}</span>
              <span v-if="row.cue.triggers.midi.enabled" class="badge" title="MIDI">🎹</span>
              <span v-if="row.cue.notes" class="badge" :title="row.cue.notes">ⓘ</span>
            </td>
            <td class="c-target muted">{{ targetText(row.cue) }}</td>
            <td class="c-time mono muted">{{ row.cue.preWait ? formatTime(row.cue.preWait) : '' }}</td>
            <td class="c-time mono">
              <template v-if="remaining(row.cue) !== null">-{{ formatTime(remaining(row.cue)!) }}</template>
              <template v-else-if="isInfinite(row.cue)">∞</template>
              <template v-else>{{ cueDuration(row.cue) ? formatTime(cueDuration(row.cue)) : '' }}</template>
            </td>
            <td class="c-time mono muted">
              {{
                row.cue.continueMode === 'auto-continue' && row.cue.postWait
                  ? formatTime(row.cue.postWait)
                  : row.cue.continueMode === 'auto-follow' && cueDuration(row.cue)
                    ? formatTime(cueDuration(row.cue))
                    : ''
              }}
            </td>
            <td class="c-cont" :title="contTitle(row.cue.continueMode)">{{ CONT_ICON[row.cue.continueMode] }}</td>
            <td class="c-key"><kbd v-if="row.cue.triggers.hotkey">{{ row.cue.triggers.hotkey }}</kbd></td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.cuelist {
  flex: 1;
  border-top-left-radius: 0;
}
.toolbar {
  gap: 4px;
  text-transform: none;
  letter-spacing: 0;
  font-size: 12px;
}
.toolbar button {
  padding: 3px 8px;
  font-size: 12px;
}
.toggle.on {
  background: rgba(0, 144, 255, 0.2);
  border-color: var(--accent);
}
.count {
  font-weight: 400;
}
.sep {
  width: 1px;
  align-self: stretch;
  background: var(--line);
  margin: 0 4px;
}
.scroll {
  flex: 1;
  overflow: auto;
}
table {
  width: 100%;
  border-collapse: collapse;
  table-layout: fixed;
}
thead th {
  position: sticky;
  top: 0;
  z-index: 1;
  background: var(--bg-2);
  text-align: left;
  font-weight: 500;
  color: var(--text-3);
  font-size: 11px;
  padding: 6px 6px;
  border-bottom: 1px solid var(--line);
}
td {
  padding: 0 6px;
  height: 32px;
  border-bottom: 1px solid #23262d;
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}
tbody tr {
  position: relative;
  cursor: default;
  background:
    linear-gradient(90deg, rgba(46, 204, 113, 0.22) calc(var(--progress) * 100%), transparent calc(var(--progress) * 100%)),
    linear-gradient(90deg, var(--cue-color) 4px, transparent 4px);
}
tbody tr:hover {
  background-color: rgba(255, 255, 255, 0.025);
}
tbody tr.selected {
  background-color: rgba(0, 144, 255, 0.13);
}
tbody tr.playhead {
  outline: 2px solid var(--accent);
  outline-offset: -2px;
}
tbody tr.child td {
  background-color: rgba(255, 255, 255, 0.015);
}
tbody tr.group .c-name {
  font-weight: 600;
}
tbody tr.running .c-name {
  color: #7dffb0;
  font-weight: 600;
}
tbody tr.prewait {
  background:
    linear-gradient(90deg, rgba(255, 197, 61, 0.2) calc(var(--progress) * 100%), transparent calc(var(--progress) * 100%)),
    linear-gradient(90deg, var(--cue-color) 4px, transparent 4px);
}
tbody tr.disarmed td:not(.c-st):not(.c-ph) {
  opacity: 0.4;
}
tbody tr.memo .c-name {
  font-style: italic;
  color: var(--text-2);
}
tbody tr.drop-before td {
  box-shadow: inset 0 2px 0 var(--accent);
}
tbody tr.drop-after td {
  box-shadow: inset 0 -2px 0 var(--accent);
}
tbody tr.drop-inside td {
  box-shadow: inset 0 0 0 2px var(--accent);
}
.empty td {
  height: 120px;
  text-align: center;
  color: var(--text-2);
  white-space: normal;
}
.c-grip {
  width: 20px;
  color: var(--text-3);
  cursor: grab;
  text-align: center;
  font-size: 10px;
}
.c-ph {
  width: 20px;
  text-align: center;
  cursor: pointer;
}
.ph {
  color: var(--accent);
}
.c-st {
  width: 26px;
  text-align: center;
}
.st {
  font-size: 12px;
}
.st.running {
  color: var(--go);
}
.st.paused {
  color: var(--warn);
}
.st.broken {
  color: var(--stop);
  font-weight: 700;
  cursor: help;
}
.c-num {
  width: 52px;
  font-weight: 600;
}
.c-type {
  width: 26px;
  text-align: center;
  color: var(--text-2);
}
.c-name {
  width: 32%;
}
.indent {
  display: inline-block;
  width: calc(var(--depth) * 18px);
}
.chev {
  padding: 0 4px;
  margin-right: 4px;
  border: none;
  background: none;
  color: var(--text-2);
  font-size: 11px;
}
.c-target {
  width: auto;
}
.c-time {
  width: 76px;
  text-align: right;
}
.c-cont {
  width: 26px;
  text-align: center;
  color: var(--accent);
  font-size: 15px;
}
.c-key {
  width: 64px;
  text-align: center;
}
.badge {
  margin-left: 6px;
  color: var(--text-2);
  font-size: 11px;
}
</style>
