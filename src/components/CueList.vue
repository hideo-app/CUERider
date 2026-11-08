<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'
import { ClipboardPaste, Copy, CopyPlus, ListOrdered, Scissors, Square, SquareCheckBig, Trash2, Ungroup } from 'lucide-vue-next'
import { useShowStore, cueTypeLabel } from '../stores/show'
import type { BusId, Cue } from '../types'
import { t } from '../i18n'
import CueTypeMenu from './CueTypeMenu.vue'
import CueRow from './CueRow.vue'
import CueTypeIcon from './CueTypeIcon.vue'
import BusSelect from './BusSelect.vue'
import ListVideoSelect from './ListVideoSelect.vue'
import { openContextMenu } from '../utils/contextMenu'
import { cueRowMenu, listMenu } from '../utils/menus'

const show = useShowStore()
const emit = defineEmits<{ renumber: [] }>()

const selectedSet = computed(() => new Set(show.selectedIds))

/** right-click: a row's menu (the row is selected on mousedown), else the list's */
function onContextMenu(e: MouseEvent) {
  const el = e.target as HTMLElement
  if (el.closest('thead, input, textarea, select')) return
  const id = (el.closest('tr[data-id]') as HTMLElement | null)?.dataset.id
  const cue = id ? show.cueById(id) : undefined
  openContextMenu(e, cue ? cueRowMenu(cue) : listMenu())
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

/** row pressed outside the grip: a click selects, moving a few pixels starts the drag */
function armDrag(e: MouseEvent, c: Cue, deferSelect: boolean) {
  const sx = e.clientX
  const sy = e.clientY
  if (show.canEdit) e.preventDefault() // no text selection while dragging
  const move = (ev: MouseEvent) => {
    if (Math.abs(ev.clientX - sx) + Math.abs(ev.clientY - sy) < 5) return
    cleanup()
    if (!show.canEdit) return
    startDrag(ev, c)
    onDragMove(ev)
  }
  const up = () => {
    cleanup()
    // plain click on a selected row: now narrow the selection to it
    if (deferSelect) show.select(c.id, 'single')
  }
  const cleanup = () => {
    window.removeEventListener('mousemove', move)
    window.removeEventListener('mouseup', up)
  }
  window.addEventListener('mousemove', move)
  window.addEventListener('mouseup', up, { once: true })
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

/** toolbar copy / cut: also put the cues on the system clipboard (for another CueRider window) */
function copyToClipboard(cut: boolean) {
  const text = cut ? show.cutSelected() : show.copySelected()
  if (text) navigator.clipboard?.writeText(text).catch(() => {})
}

// keep the playhead row and a single selected row (arrows, search) visible
async function scrollToRow(id: string | null | undefined) {
  if (!id) return
  await nextTick()
  body.value?.querySelector(`tr[data-id="${id}"]`)?.scrollIntoView({ block: 'nearest' })
}
watch(() => show.playheadId, scrollToRow)
watch(
  () => (show.selectedIds.length === 1 ? show.selectedIds[0] : null),
  scrollToRow,
)
</script>

<template>
  <section class="panel cuelist">
    <div class="panel-head toolbar">
      <span class="count muted">{{ t('list.count', { n: show.rows.length }) }}</span>
      <div class="spacer"></div>
      <template v-if="editable">
        <label class="bus-default muted" :title="t('bus.listDefaultTitle')">
          <span class="lbl">{{ t('bus.listDefault') }}</span>
          <BusSelect :model-value="show.activeList.bus" @update:model-value="(v) => (show.activeList.bus = v as BusId)" />
        </label>
        <label class="bus-default muted" :title="t('video.listDefaultTitle')">
          <span class="lbl">{{ t('video.listDefault') }}</span>
          <ListVideoSelect :list="show.activeList" />
        </label>
        <span class="sep"></span>
        <button @click="show.newCueOfType('audio')" :title="t('list.addAudio') + ' (Ctrl+1)'"><CueTypeIcon type="audio" /> <span class="lbl">{{ cueTypeLabel('audio') }}</span></button>
        <button @click="show.newCueOfType('video')" :title="t('list.addVideo') + ' (Ctrl+3)'"><CueTypeIcon type="video" /> <span class="lbl">{{ cueTypeLabel('video') }}</span></button>
        <button @click="show.newCueOfType('group')" :title="t('list.addGroup') + ' (Ctrl+0)'"><CueTypeIcon type="group" /> <span class="lbl">{{ cueTypeLabel('group') }}</span></button>
        <button @click="show.newCueOfType('fade')" :title="t('list.addFade') + ' (Ctrl+7)'"><CueTypeIcon type="fade" /> <span class="lbl">{{ cueTypeLabel('fade') }}</span></button>
        <CueTypeMenu @pick="show.newCueOfType" />
        <span class="sep"></span>
        <button class="icon" :disabled="!show.selectedIds.length" @click="copyToClipboard(true)" :title="t('clip.cut') + ' (Ctrl+X)'" :aria-label="t('clip.cut') + ' (Ctrl+X)'"><Scissors :size="15" /></button>
        <button class="icon" :disabled="!show.selectedIds.length" @click="copyToClipboard(false)" :title="t('clip.copy') + ' (Ctrl+C)'" :aria-label="t('clip.copy') + ' (Ctrl+C)'"><Copy :size="15" /></button>
        <button class="icon" :disabled="!show.clipboard.length" @click="show.paste()" :title="t('clip.paste') + ' (Ctrl+V)'" :aria-label="t('clip.paste') + ' (Ctrl+V)'"><ClipboardPaste :size="15" /></button>
        <button class="icon" :disabled="!show.selectedIds.length" @click="show.duplicateSelected()" :title="t('list.duplicate') + ' (Ctrl+D)'" :aria-label="t('list.duplicate') + ' (Ctrl+D)'"><CopyPlus :size="15" /></button>
        <button class="icon" :disabled="!show.selectedIds.length" @click="show.ungroupSelected()" :title="t('list.ungroup')" :aria-label="t('list.ungroup')"><Ungroup :size="15" /></button>
        <button class="icon" :disabled="!show.selectedIds.length" @click="show.deleteSelected()" :title="t('list.delete')" :aria-label="t('list.delete')"><Trash2 :size="15" /></button>
        <button class="icon" :disabled="!show.cues.length" @click="emit('renumber')" :title="t('list.renumber') + ' (Ctrl+R)'" :aria-label="t('list.renumber') + ' (Ctrl+R)'"><ListOrdered :size="15" /></button>
        <span class="sep"></span>
      </template>
      <button
        class="icon toggle"
        :class="{ on: show.show.settings.autoRemovePlayed }"
        @click="show.show.settings.autoRemovePlayed = !show.show.settings.autoRemovePlayed"
        :title="t('list.autoRemoveTitle')"
      >
        <component :is="show.show.settings.autoRemovePlayed ? SquareCheckBig : Square" :size="15" /> <span class="lbl">{{ t('list.autoRemove') }}</span>
      </button>
    </div>

    <div class="scroll" @contextmenu="onContextMenu">
      <table :class="{ editable }">
        <thead>
          <tr>
            <th class="c-grip"></th>
            <th class="c-ph"></th>
            <th class="c-st"></th>
            <th class="c-num">#</th>
            <th class="c-type"></th>
            <th class="c-name">{{ t('list.colName') }}</th>
            <th class="c-target">{{ t('list.colTarget') }}</th>
            <th class="c-time c-pre">{{ t('list.colPreWait') }}</th>
            <th class="c-time">{{ t('list.colDuration') }}</th>
            <th class="c-time c-post">{{ t('list.colPostWait') }}</th>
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
          <CueRow
            v-for="row in show.rows"
            :key="row.cue.id"
            :cue="row.cue"
            :depth="row.depth"
            :selected="selectedSet.has(row.cue.id)"
            :editable="editable"
            :drop-where="dragIds && drop?.id === row.cue.id ? drop.where : null"
            @drag-start="startDrag($event, row.cue)"
            @row-press="(e: MouseEvent, defer: boolean) => armDrag(e, row.cue, defer)"
          />
        </tbody>
      </table>
    </div>
  </section>
</template>

<style scoped>
.cuelist {
  flex: 1;
  border-top-left-radius: 0;
  /* its width comes from the shell's flex layout, so size containment is safe */
  container: cuelist / inline-size;
}
.toolbar {
  gap: 4px;
  text-transform: none;
  letter-spacing: 0;
  font-size: 12px;
  /* narrow windows: the buttons wrap to a second row instead of overflowing the panel */
  flex-wrap: wrap;
  row-gap: 4px;
  padding-top: 4px;
  padding-bottom: 4px;
}
.toolbar button,
.toolbar :deep(.menu-root > button) {
  /* one height for every toolbar button: labelled, icon-only and the "More" menu */
  box-sizing: border-box;
  height: 26px;
  padding: 0 8px;
  font-size: 12px;
  line-height: 1;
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
  /* scrollIntoView: keep rows clear of the sticky header, and one next cue visible below the playhead */
  scroll-padding-top: 28px;
  scroll-padding-bottom: 33px;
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
/* rows render in CueRow: its root <tr> carries this component's scope id, its cells need :deep */
tbody :deep(td) {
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
tbody tr.child :deep(td) {
  background-color: rgba(255, 255, 255, 0.015);
}
tbody tr.group :deep(.c-name) {
  font-weight: 600;
}
tbody tr.running :deep(.c-name) {
  color: #7dffb0;
  font-weight: 600;
}
tbody tr.prewait {
  background:
    linear-gradient(90deg, rgba(255, 197, 61, 0.2) calc(var(--progress) * 100%), transparent calc(var(--progress) * 100%)),
    linear-gradient(90deg, var(--cue-color) 4px, transparent 4px);
}
tbody tr.downloading {
  background:
    linear-gradient(90deg, rgba(0, 144, 255, 0.16) calc(var(--progress) * 100%), transparent calc(var(--progress) * 100%)),
    linear-gradient(90deg, var(--cue-color) 4px, transparent 4px);
}
tbody tr.disarmed :deep(td:not(.c-st):not(.c-ph)) {
  opacity: 0.55;
}
tbody tr.memo :deep(.c-name) {
  font-style: italic;
  color: var(--text-2);
}
tbody tr.drop-before :deep(td) {
  box-shadow: inset 0 2px 0 var(--accent);
}
tbody tr.drop-after :deep(td) {
  box-shadow: inset 0 -2px 0 var(--accent);
}
tbody tr.drop-inside :deep(td) {
  box-shadow: inset 0 0 0 2px var(--accent);
}
.empty td {
  height: 120px;
  text-align: center;
  color: var(--text-2);
  white-space: normal;
}
table :deep(.c-grip) {
  width: 20px;
  color: var(--text-3);
  text-align: center;
  font-size: 10px;
}
table.editable :deep(.c-grip) {
  cursor: grab;
}
table :deep(.c-ph) {
  width: 20px;
  text-align: center;
  cursor: pointer;
}
tbody :deep(.ph) {
  color: var(--accent);
}
table :deep(.c-st) {
  width: 26px;
  text-align: center;
}
tbody :deep(.st) {
  font-size: 12px;
}
tbody :deep(.st.running) {
  color: var(--go);
}
tbody :deep(.st.paused) {
  color: var(--warn);
}
/* the site a cue was downloaded from: opens its page */
tbody :deep(.src-link) {
  flex: none;
  display: inline-flex;
  align-items: center;
  padding: 2px;
  margin-left: 4px;
  min-height: 0;
  border: none;
  background: none;
  color: var(--text-2);
  cursor: pointer;
}
/* each site in its own colour (the other sites stay grey) */
tbody :deep(.src-link.site-instagram) {
  color: #e1306c;
}
tbody :deep(.src-link.site-youtube) {
  color: #ff0033;
}
tbody :deep(.src-link.site-tiktok) {
  color: #25f4ee;
}
tbody :deep(.src-link:hover) {
  filter: brightness(1.25);
}
tbody :deep(.st.downloading) {
  color: var(--accent);
}
tbody :deep(.st.disarmed) {
  color: var(--text-2);
}
tbody :deep(.st.broken) {
  color: var(--stop);
  font-weight: 700;
  cursor: help;
}
table :deep(.c-num) {
  width: 52px;
  font-weight: 600;
}
table :deep(.c-type) {
  width: 30px;
  padding: 0 4px;
  text-overflow: clip;
  text-align: center;
  color: var(--text-2);
}
table :deep(.c-name) {
  width: 32%;
}
tbody :deep(.indent) {
  display: inline-block;
  width: calc(var(--depth) * 18px);
}
tbody :deep(.chev) {
  min-width: 24px;
  min-height: 24px;
  justify-content: center;
  padding: 0;
  margin-right: 2px;
  border: none;
  background: none;
  color: var(--text-2);
  font-size: 11px;
}
table :deep(.c-target) {
  width: auto;
}
table :deep(.c-time) {
  width: 76px;
  text-align: right;
}
table :deep(.c-cont) {
  width: 32px;
  padding: 0 4px;
  text-overflow: clip;
  text-align: center;
  color: var(--accent);
  font-size: 15px;
}
table :deep(.c-key) {
  width: 64px;
  text-align: center;
}
tbody :deep(.cell-edit) {
  width: 100%;
  height: 24px;
  padding: 1px 5px;
  font-size: inherit;
  text-align: inherit;
}
tbody :deep(.name-line) {
  display: flex;
  align-items: center;
  min-width: 0;
}
tbody :deep(.name-line .nm) {
  flex: 0 1 auto;
  min-width: 0;
  overflow: hidden;
  text-overflow: ellipsis;
}
tbody :deep(.name-line .badge),
tbody :deep(.name-line .chev),
tbody :deep(.name-line .indent) {
  flex: none;
}
tbody :deep(.cell-edit.name-edit) {
  flex: 1 1 auto;
  min-width: 0;
  width: auto;
}
/* narrow list (window minimum): pre/post-wait give their space to Name and Target */
@container cuelist (max-width: 820px) {
  table :deep(.c-pre),
  table :deep(.c-post) {
    display: none;
  }
  /* the duration stays 76px: a clipped "00:01…" is useless on air */
}
@container cuelist (max-width: 640px) {
  table :deep(.c-key) {
    width: 44px;
  }
}
/* a third of a laptop screen: the name gets the room, the file/target stays in the inspector and tooltip */
@container cuelist (max-width: 540px) {
  table :deep(.c-target) {
    display: none;
  }
  .toolbar .count {
    display: none;
  }
  .toolbar button,
  .toolbar :deep(.menu-root > button) {
    padding: 0 5px;
  }
  .toolbar .sep {
    margin: 0 1px;
  }
}
/* toolbar: icons only (labels stay in the titles) so it keeps to one row on laptops */
@container cuelist (max-width: 1000px) {
  .toolbar .lbl {
    display: none;
  }
  .toolbar button,
  .toolbar :deep(.menu-root > button) {
    padding: 0 6px;
  }
}
tbody :deep(.c-target.warn) {
  color: var(--warn);
}
tbody :deep(.t-ico) {
  margin-right: 4px;
}
tbody :deep(.c-grip) {
  color: var(--text-3);
}
tbody :deep(.chev) {
  vertical-align: middle;
}
tbody :deep(.badge) {
  display: inline-flex;
  align-items: center;
  gap: 2px;
  margin-left: 6px;
  color: var(--text-2);
  font-size: 11px;
}
</style>
