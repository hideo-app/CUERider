<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'
import { useShowStore, cueTypeLabel } from '../stores/show'
import { t } from '../i18n'
import { useTransportStore } from '../stores/transport'
import type { Cue, CueType } from '../types'
import { isMediaCue } from '../types'
import { formatTime } from '../utils/format'
import { pickMediaFiles } from '../platform'

const show = useShowStore()
const transport = useTransportStore()

const TYPE_ICON: Record<CueType, string> = { audio: '♪', video: '▶', fade: '◢', stop: '■', wait: '⏱', memo: '✎' }
const CONT_ICON = { none: '', 'auto-continue': '↓', 'auto-follow': '⤵' }
const contTitle = (m: Cue['continueMode']) => (m === 'none' ? '' : t(m === 'auto-continue' ? 'list.autoContinueTitle' : 'list.autoFollowTitle'))

function cueDuration(c: Cue): number {
  if (isMediaCue(c)) {
    const end = c.endAt > 0 ? c.endAt : c.fileDuration
    return Math.max(0, end - c.startAt)
  }
  if (c.type === 'fade' || c.type === 'wait') return c.duration
  if (c.type === 'stop') return c.fadeTime
  return 0
}

function targetText(c: Cue): string {
  if (isMediaCue(c)) return c.fileName || '⚠ ' + t('list.noFile')
  if (c.type === 'fade' || c.type === 'stop') {
    if (!c.targetId) return c.type === 'stop' ? t('list.everything') : '⚠ ' + t('list.noTarget')
    const target = show.cueById(c.targetId)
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

function onRowClick(e: MouseEvent, c: Cue) {
  show.select(c.id, e.shiftKey ? 'range' : e.ctrlKey || e.metaKey ? 'toggle' : 'single')
}

async function addMedia(kind: 'audio' | 'video') {
  const files = await pickMediaFiles(kind)
  if (files.length) show.addMediaFiles(files, kind)
}

// ---------- pointer-based reordering (HTML5 DnD conflicts with OS file drop in WebView2) ----------
const body = ref<HTMLElement>()
const dragIds = ref<string[] | null>(null)
const dropIndex = ref(-1)

function startDrag(e: MouseEvent, c: Cue) {
  e.preventDefault()
  if (!show.selectedIds.includes(c.id)) show.select(c.id)
  dragIds.value = [...show.selectedIds]
  window.addEventListener('mousemove', onDragMove)
  window.addEventListener('mouseup', endDrag, { once: true })
}

function onDragMove(e: MouseEvent) {
  const rows = body.value?.querySelectorAll<HTMLElement>('tr[data-index]')
  if (!rows) return
  let idx = rows.length
  for (const r of rows) {
    const rect = r.getBoundingClientRect()
    if (e.clientY < rect.top + rect.height / 2) {
      idx = Number(r.dataset.index)
      break
    }
  }
  dropIndex.value = idx
}

function endDrag() {
  window.removeEventListener('mousemove', onDragMove)
  if (dragIds.value && dropIndex.value >= 0) show.moveCues(dragIds.value, dropIndex.value)
  dragIds.value = null
  dropIndex.value = -1
}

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
      <span>{{ t('list.title') }}</span>
      <span class="muted count">{{ show.cues.length }}</span>
      <div class="spacer"></div>
      <button @click="addMedia('audio')" :title="t('list.addAudio')">♪ {{ t('cueType.audio') }}</button>
      <button @click="addMedia('video')" :title="t('list.addVideo')">▶ {{ t('cueType.video') }}</button>
      <button @click="show.addCue('fade')" :title="t('list.addFade')">◢ {{ t('cueType.fade') }}</button>
      <button @click="show.addCue('stop')" :title="t('list.addStop')">■ {{ t('cueType.stop') }}</button>
      <button @click="show.addCue('wait')" :title="t('list.addWait')">⏱ {{ t('cueType.wait') }}</button>
      <button @click="show.addCue('memo')" :title="t('list.addMemo')">✎ {{ t('cueType.memo') }}</button>
      <span class="sep"></span>
      <button class="icon" :disabled="!show.selectedIds.length" @click="show.duplicateSelected()" :title="t('list.duplicate') + ' (Ctrl+D)'">⧉</button>
      <button class="icon" :disabled="!show.selectedIds.length" @click="show.deleteSelected()" :title="t('list.delete')">🗑</button>
      <button class="icon" :disabled="!show.cues.length" @click="show.renumberAll()" :title="t('list.renumber')">#↻</button>
      <span class="sep"></span>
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
            <th class="c-num">#</th>
            <th class="c-type"></th>
            <th class="c-name">{{ t('list.colName') }}</th>
            <th class="c-target">{{ t('list.colTarget') }}</th>
            <th class="c-time">Pre-wait</th>
            <th class="c-time">{{ t('list.colDuration') }}</th>
            <th class="c-cont"></th>
            <th class="c-key">{{ t('list.colKey') }}</th>
          </tr>
        </thead>
        <tbody ref="body">
          <tr v-if="!show.cues.length" class="empty">
            <td colspan="10">
              {{ t('list.empty') }}
              <div class="muted">{{ t('list.emptyHint') }}</div>
            </td>
          </tr>
          <tr
            v-for="(c, i) in show.cues"
            :key="c.id"
            :data-index="i"
            :data-id="c.id"
            :class="{
              selected: show.selectedIds.includes(c.id),
              playhead: show.playheadId === c.id,
              running: transport.runningByRef.has(c.id),
              prewait: transport.runningByRef.get(c.id)?.state === 'prewait',
              paused: transport.runningByRef.get(c.id)?.state === 'paused',
              disabled: c.disabled,
              memo: c.type === 'memo',
              'drop-before': dragIds && dropIndex === i,
              'drop-after': dragIds && dropIndex === show.cues.length && i === show.cues.length - 1,
            }"
            :style="{ '--cue-color': c.color || 'transparent', '--progress': progress(c) }"
            @mousedown="onRowClick($event, c)"
            @dblclick="show.setPlayhead(c.id)"
          >
            <td class="c-grip" @mousedown.stop="startDrag($event, c)" :title="t('list.dragTitle')">⋮⋮</td>
            <td class="c-ph" @mousedown.stop="show.setPlayhead(c.id)" :title="t('list.setPlayhead')">
              <span v-if="show.playheadId === c.id" class="ph">▶</span>
            </td>
            <td class="c-num mono">{{ c.number }}</td>
            <td class="c-type" :title="cueTypeLabel(c.type)">{{ TYPE_ICON[c.type] }}</td>
            <td class="c-name">
              <span>{{ c.name }}</span>
              <span v-if="'loop' in c && c.loop" class="badge" title="Loop">⟲</span>
              <span v-if="c.notes" class="badge" :title="c.notes">ⓘ</span>
            </td>
            <td class="c-target muted">{{ targetText(c) }}</td>
            <td class="c-time mono muted">{{ c.preWait ? formatTime(c.preWait) : '' }}</td>
            <td class="c-time mono">
              <template v-if="transport.runningByRef.get(c.id)?.state === 'running' || transport.runningByRef.get(c.id)?.state === 'paused'">
                -{{ formatTime(Math.max(0, (transport.runningByRef.get(c.id)?.duration ?? 0) - (transport.runningByRef.get(c.id)?.elapsed ?? 0))) }}
              </template>
              <template v-else>{{ cueDuration(c) ? formatTime(cueDuration(c)) : '' }}</template>
            </td>
            <td class="c-cont" :title="contTitle(c.continueMode)">{{ CONT_ICON[c.continueMode] }}</td>
            <td class="c-key"><kbd v-if="c.hotkey">{{ c.hotkey }}</kbd></td>
          </tr>
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.cuelist {
  flex: 1;
}
.toolbar {
  gap: 4px;
  text-transform: none;
  letter-spacing: 0;
  font-size: 12px;
}
.toolbar > span:first-child {
  text-transform: uppercase;
  letter-spacing: 0.06em;
  font-size: 11px;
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
  height: 34px;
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
tbody tr.running .c-name {
  color: #7dffb0;
  font-weight: 600;
}
tbody tr.prewait {
  background:
    linear-gradient(90deg, rgba(255, 197, 61, 0.2) calc(var(--progress) * 100%), transparent calc(var(--progress) * 100%)),
    linear-gradient(90deg, var(--cue-color) 4px, transparent 4px);
}
tbody tr.paused .c-name {
  color: var(--warn);
}
tbody tr.disabled {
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
.empty td {
  height: 120px;
  text-align: center;
  color: var(--text-2);
  white-space: normal;
}
.c-grip {
  width: 22px;
  color: var(--text-3);
  cursor: grab;
  text-align: center;
  font-size: 10px;
}
.c-ph {
  width: 22px;
  text-align: center;
  cursor: pointer;
}
.ph {
  color: var(--accent);
}
.c-num {
  width: 56px;
  font-weight: 600;
}
.c-type {
  width: 26px;
  text-align: center;
  color: var(--text-2);
}
.c-name {
  width: 34%;
}
.c-target {
  width: auto;
}
.c-time {
  width: 84px;
  text-align: right;
}
.c-cont {
  width: 28px;
  text-align: center;
  color: var(--accent);
  font-size: 15px;
}
.c-key {
  width: 70px;
  text-align: center;
}
.badge {
  margin-left: 6px;
  color: var(--text-2);
  font-size: 11px;
}
</style>
